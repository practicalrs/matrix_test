//! Message domain models: what the application knows about one room
//! message, independent of the SDK's event types.
//!
//! Identifiers are Ruma's (`OwnedEventId`, `OwnedRoomId`, `OwnedUserId`).
//! Message bodies are arbitrary text written by other people: render them
//! through a terminal-safe filter before printing.

use std::fmt;
use std::str::FromStr;

use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, OwnedEventId, OwnedRoomId, OwnedUserId, UInt};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Upper bound for an outgoing body, measured as its JSON string encoding
/// (quotes and escapes included).
///
/// A whole Matrix event, with all its fields, may be at most 65 536 bytes.
/// Measuring the JSON encoding, not the raw text, bounds the cost of escapes
/// (a control character becomes six bytes). In an encrypted room the content
/// is sent as base64 Megolm ciphertext, about 4/3 of the plaintext plus
/// headers, so 32 KiB of encoded body still fits with room to spare.
pub const MAX_BODY_JSON_BYTES: usize = 32 * 1024;

/// Text of a message.
///
/// Kept exactly as written: no trimming, no newline or Unicode
/// normalization. `Debug` shows only the length, so a stray `{:?}` in a log
/// line does not leak message contents.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MessageBody(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MessageBodyError {
    #[error("the message is empty")]
    Empty,
    #[error("the message contains only whitespace")]
    Blank,
    #[error(
        "the message is too long ({encoded} bytes once encoded; the limit is {MAX_BODY_JSON_BYTES}); it was not sent or shortened"
    )]
    TooLong { encoded: usize },
}

impl MessageBody {
    /// Validates text to be sent. Rejects empty and whitespace-only text and
    /// text over [`MAX_BODY_JSON_BYTES`]; never alters the text.
    pub fn new(text: String) -> Result<Self, MessageBodyError> {
        if text.is_empty() {
            return Err(MessageBodyError::Empty);
        }
        if text.trim().is_empty() {
            return Err(MessageBodyError::Blank);
        }
        let encoded = json_string_len(&text);
        if encoded > MAX_BODY_JSON_BYTES {
            return Err(MessageBodyError::TooLong { encoded });
        }
        Ok(Self(text))
    }

    /// Wraps the body of a received event. Not validated: what others sent
    /// is shown as it is (even empty), never rejected.
    pub fn from_received(text: String) -> Self {
        Self(text)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// Length of `text` encoded as a JSON string, as serde_json writes it.
fn json_string_len(text: &str) -> usize {
    2 + text
        .chars()
        .map(|c| match c {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{08}' | '\u{0C}' => 2,
            c if (c as u32) < 0x20 => 6,
            c => c.len_utf8(),
        })
        .sum::<usize>()
}

impl FromStr for MessageBody {
    type Err = MessageBodyError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s.to_owned())
    }
}

impl fmt::Display for MessageBody {
    /// The raw text. Not terminal-safe: filter it before printing.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for MessageBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MessageBody(<{} bytes>)", self.0.len())
    }
}

/// The `msgtype` of an `m.room.message` event, as far as this client
/// understands it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    /// `m.text`
    Text,
    /// `m.notice` (usually sent by bots)
    Notice,
    /// `m.emote` (`/me` actions)
    Emote,
    /// Any other message type (images, files, ...), and messages whose
    /// content could not be read at all (see [`MessageEncryptionState`]).
    Unsupported,
}

impl fmt::Display for MessageKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Text => "text",
            Self::Notice => "notice",
            Self::Emote => "emote",
            Self::Unsupported => "unsupported",
        })
    }
}

/// How a message reached this client, as reported by the SDK.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageEncryptionState {
    /// Sent unencrypted: the event on the wire was the message itself.
    Plaintext,
    /// Sent encrypted and decrypted by the SDK.
    Decrypted,
    /// Sent encrypted; the SDK could not decrypt it (yet). No content.
    Undecryptable,
    /// The SDK gave no information either way. Not "unencrypted".
    Unknown,
}

impl fmt::Display for MessageEncryptionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Plaintext => "plaintext",
            Self::Decrypted => "decrypted",
            Self::Undecryptable => "undecryptable",
            Self::Unknown => "unknown",
        })
    }
}

/// The sender's `origin_server_ts`: the sending homeserver's clock when the
/// event was created. A claim by that server, not an ordering: never sort
/// messages by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MessageTimestamp(MilliSecondsSinceUnixEpoch);

impl MessageTimestamp {
    pub fn new(ts: MilliSecondsSinceUnixEpoch) -> Self {
        Self(ts)
    }

    pub fn from_millis(ms: u64) -> Self {
        Self(MilliSecondsSinceUnixEpoch(
            UInt::try_from(ms).unwrap_or(UInt::MAX),
        ))
    }

    pub fn millis(&self) -> u64 {
        self.0.get().into()
    }

    /// `YYYY-MM-DD HH:MM:SS`, in UTC.
    pub fn format_utc_datetime(&self) -> String {
        let (y, mo, d, h, mi, s) = civil_utc(self.millis());
        format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
    }

    /// `HH:MM:SS`, in UTC.
    pub fn format_utc_time(&self) -> String {
        let (_, _, _, h, mi, s) = civil_utc(self.millis());
        format!("{h:02}:{mi:02}:{s:02}")
    }
}

/// Splits a Unix time in milliseconds into a UTC calendar date and time
/// (proleptic Gregorian; Howard Hinnant's `civil_from_days`).
fn civil_utc(ms: u64) -> (i64, u32, u32, u32, u32, u32) {
    let secs = ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        year,
        month,
        day,
        (rem / 3600) as u32,
        (rem % 3600 / 60) as u32,
        (rem % 60) as u32,
    )
}

/// One room message, converted from an SDK event.
///
/// `event_id` is the message's identity: the same message seen through
/// history and through the live stream has the same ID, and nothing else
/// (sender, timestamp, text) identifies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub event_id: OwnedEventId,
    pub room_id: OwnedRoomId,
    pub sender: OwnedUserId,
    pub timestamp: MessageTimestamp,
    pub kind: MessageKind,
    /// `None` when there is nothing readable to show: the message could not
    /// be decrypted, or its type is unsupported.
    pub body: Option<MessageBody>,
    pub encryption: MessageEncryptionState,
}

/// A position in a room's history, from a `/messages` response (`end`).
///
/// Opaque: never parsed, built or changed, only handed back to the SDK. A
/// different concept from [`super::SyncToken`], which is a position in the
/// sync stream; the two are not interchangeable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MessagePaginationToken(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MessagePaginationTokenError {
    #[error("the pagination token is empty")]
    Empty,
    #[error("the pagination token is too long")]
    TooLong,
    #[error("the pagination token contains spaces or control characters")]
    InvalidCharacters,
}

const MAX_PAGINATION_TOKEN_LEN: usize = 4096;

impl MessagePaginationToken {
    /// Wraps the `end` token of a `/messages` response.
    pub fn from_response(token: String) -> Self {
        Self(token)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for MessagePaginationToken {
    type Err = MessagePaginationTokenError;

    /// Accepts a token typed by the user. Only transport constraints are
    /// checked (it travels in a query parameter); its contents are the
    /// homeserver's business.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.is_empty() {
            Err(MessagePaginationTokenError::Empty)
        } else if s.len() > MAX_PAGINATION_TOKEN_LEN {
            Err(MessagePaginationTokenError::TooLong)
        } else if !s.bytes().all(|b| b.is_ascii_graphic()) {
            Err(MessagePaginationTokenError::InvalidCharacters)
        } else {
            Ok(Self(s.to_owned()))
        }
    }
}

impl fmt::Display for MessagePaginationToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How many events one history request asks for: 1 to
/// [`MessageLimit::MAX`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageLimit(u16);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MessageLimitError {
    #[error("the limit must be a whole number")]
    NotANumber,
    #[error("the limit must be between 1 and {}", MessageLimit::MAX)]
    OutOfRange,
}

impl MessageLimit {
    pub const DEFAULT: Self = Self(20);
    pub const MAX: u16 = 100;

    pub fn new(n: u16) -> Result<Self, MessageLimitError> {
        if (1..=Self::MAX).contains(&n) {
            Ok(Self(n))
        } else {
            Err(MessageLimitError::OutOfRange)
        }
    }

    pub fn get(&self) -> u16 {
        self.0
    }
}

impl Default for MessageLimit {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl FromStr for MessageLimit {
    type Err = MessageLimitError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let n: u64 = s.parse().map_err(|_| MessageLimitError::NotANumber)?;
        Self::new(u16::try_from(n).map_err(|_| MessageLimitError::OutOfRange)?)
    }
}

impl fmt::Display for MessageLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// One page of room history, oldest message first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessagePage {
    pub messages: Vec<ChatMessage>,
    /// Continue with this token to get older messages. `None`: the start of
    /// the visible history was reached.
    pub next_page: Option<MessagePaginationToken>,
    /// Events in the page that were not messages this client shows (state
    /// changes, reactions, redacted or malformed events).
    pub skipped_events: usize,
}

/// What the client knows after a send: the homeserver answered with an
/// event ID. Nothing more (other servers, the recipients' clients, read
/// status) is known from that answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendStatus {
    AcceptedByHomeserver,
}

impl fmt::Display for SendStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AcceptedByHomeserver => "accepted by homeserver",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentMessage {
    pub room_id: OwnedRoomId,
    pub event_id: OwnedEventId,
    pub sender: OwnedUserId,
    pub status: SendStatus,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_is_preserved_exactly() {
        for text in [
            "Hello Bob!",
            "  leading and trailing  ",
            "Hello Bob!\nHow are you? 🚀",
            "line\r\nwindows",
            "zażółć gęślą jaźń",
            "e\u{301}", // combining accent, not normalized
        ] {
            let body = MessageBody::new(text.to_owned()).unwrap();
            assert_eq!(body.as_str(), text);
            assert_eq!(body.to_string(), text);
            let json = serde_json::to_string(&body).unwrap();
            assert_eq!(json, serde_json::to_string(text).unwrap());
        }
    }

    #[test]
    fn empty_and_blank_bodies_are_rejected() {
        assert_eq!(
            MessageBody::new(String::new()),
            Err(MessageBodyError::Empty)
        );
        assert_eq!(
            MessageBody::new(" \n\t ".to_owned()),
            Err(MessageBodyError::Blank)
        );
        // Received bodies are never rejected.
        assert_eq!(MessageBody::from_received(String::new()).as_str(), "");
    }

    #[test]
    fn body_limit_counts_the_json_encoding() {
        let max_plain = "a".repeat(MAX_BODY_JSON_BYTES - 2);
        assert!(MessageBody::new(max_plain.clone()).is_ok());
        assert!(matches!(
            MessageBody::new(format!("{max_plain}a")),
            Err(MessageBodyError::TooLong { .. })
        ));
        // Control characters cost six bytes each once escaped.
        let controls = "\u{1}".repeat(MAX_BODY_JSON_BYTES / 6 + 1);
        assert!(matches!(
            MessageBody::new(controls),
            Err(MessageBodyError::TooLong { .. })
        ));
        for text in ["a\"b\\c\n\t\u{1}🚀", "\u{8}\u{c}\r"] {
            assert_eq!(
                json_string_len(text),
                serde_json::to_string(text).unwrap().len(),
                "{text:?}"
            );
        }
    }

    #[test]
    fn body_debug_hides_contents() {
        let body = MessageBody::new("secret plans".to_owned()).unwrap();
        let out = format!("{body:?}");
        assert!(!out.contains("secret"), "{out}");
        assert!(out.contains("12 bytes"));
    }

    #[test]
    fn limit_bounds() {
        assert_eq!(MessageLimit::default().get(), 20);
        assert_eq!("1".parse::<MessageLimit>().unwrap().get(), 1);
        assert_eq!("100".parse::<MessageLimit>().unwrap().get(), 100);
        for bad in ["0", "101", "70000", "-1", "x", ""] {
            assert!(bad.parse::<MessageLimit>().is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn pagination_token_is_opaque() {
        for raw in ["t47429-4392820_219380_26003_2265", "s1_2_3", "YWJj+/=="] {
            let t: MessagePaginationToken = raw.parse().unwrap();
            assert_eq!(t.as_str(), raw);
            assert_eq!(t.to_string(), raw);
        }
        for bad in ["", "a b", "a\nb"] {
            assert!(bad.parse::<MessagePaginationToken>().is_err(), "{bad:?}");
        }
        assert!("x".repeat(4097).parse::<MessagePaginationToken>().is_err());
    }

    #[test]
    fn timestamps_format_as_utc() {
        let ts = MessageTimestamp::from_millis(0);
        assert_eq!(ts.format_utc_datetime(), "1970-01-01 00:00:00");
        // 2026-12-08 14:32:10.500 UTC
        let ts = MessageTimestamp::from_millis(1_796_740_330_500);
        assert_eq!(ts.format_utc_datetime(), "2026-12-08 14:32:10");
        assert_eq!(ts.format_utc_time(), "14:32:10");
        // Leap day.
        let ts = MessageTimestamp::from_millis(951_782_400_000);
        assert_eq!(ts.format_utc_datetime(), "2000-02-29 00:00:00");
    }

    #[test]
    fn enums_serialize_in_snake_case() {
        assert_eq!(serde_json::to_value(MessageKind::Notice).unwrap(), "notice");
        assert_eq!(
            serde_json::to_value(MessageEncryptionState::Undecryptable).unwrap(),
            "undecryptable"
        );
        assert_eq!(
            serde_json::to_value(SendStatus::AcceptedByHomeserver).unwrap(),
            "accepted_by_homeserver"
        );
    }
}
