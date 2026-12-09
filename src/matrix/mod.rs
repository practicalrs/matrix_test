//! Everything that touches the Matrix SDK.

pub mod authentication;
pub mod client_factory;
pub mod messages;
pub mod rooms;
pub mod session;
pub mod synchronization;

pub use client_factory::{MatrixClientFactory, RetryPolicy};
pub use session::PersistedClientSession;

/// Builders for SDK values that unit tests of the error mapping need.
#[cfg(test)]
pub(crate) mod test_support {
    use matrix_sdk::Client;
    use matrix_sdk::ruma::api::client::uiaa::UiaaResponse;
    use matrix_sdk::ruma::api::error::{
        Error as ApiError, ErrorBody, FromHttpResponseError, StandardErrorBody,
    };
    use matrix_sdk::ruma::exports::http::StatusCode;

    /// The error the SDK returns when the homeserver answers `status` with
    /// a standard Matrix error body.
    pub fn api_error(status: u16, errcode: &str, message: &str) -> matrix_sdk::Error {
        let body: StandardErrorBody =
            serde_json::from_value(serde_json::json!({ "errcode": errcode, "error": message }))
                .unwrap();
        let error = ApiError::new(
            StatusCode::from_u16(status).unwrap(),
            ErrorBody::Standard(body),
        );
        matrix_sdk::HttpError::Api(Box::new(FromHttpResponseError::Server(
            UiaaResponse::MatrixError(error),
        )))
        .into()
    }

    /// A client with an in-memory store and no session. It is never used to
    /// contact the homeserver.
    pub async fn offline_client() -> Client {
        Client::builder()
            .homeserver_url("http://localhost:9")
            .build()
            .await
            .unwrap()
    }
}
