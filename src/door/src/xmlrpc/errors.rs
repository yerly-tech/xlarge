use xlarge_platform::error::AppError;

pub(super) fn bad() -> AppError {
    AppError::new("xmlrpc.bad_body")
}

pub(super) fn too_large() -> AppError {
    AppError::new("xmlrpc.too_large")
}

pub(super) fn call_error() -> AppError {
    AppError::new("xmlrpc.bad_call")
}

pub(super) fn unknown(method: &str) -> AppError {
    AppError::new("xmlrpc.unknown_method").with("method", method)
}
