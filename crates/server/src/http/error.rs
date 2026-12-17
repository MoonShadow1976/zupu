use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use zupu_application::{AdminError, AuthError, ServiceError, StoreError};

/// 把用例错误翻译成 HTTP。
///
/// 映射规则集中在这一处：领域错误 422，找不到 404，冲突 409，
/// 身份不符 401、权限不足 403，其余 500。这样新增一个用例不需要重新考虑状态码。
pub enum ApiError {
    Service(ServiceError),
    /// 请求本身就没成形（比如上传的文件不是 UTF-8），与“数据处理失败”是两回事。
    BadRequest(String),
    Unauthorized,
    Forbidden(String),
}

impl ApiError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::BadRequest(message.into())
    }
}

impl From<ServiceError> for ApiError {
    fn from(error: ServiceError) -> Self {
        Self::Service(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::BadRequest(message) => (StatusCode::BAD_REQUEST, "bad_request", message),
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "请先登录".to_owned(),
            ),
            Self::Forbidden(message) => (StatusCode::FORBIDDEN, "forbidden", message),
            Self::Service(error) => {
                let (status, code) = classify(&error);
                // 500 才记日志：4xx 是调用方的问题，属于正常业务流，
                // 记下来只会淹没真正的故障。
                if status == StatusCode::INTERNAL_SERVER_ERROR {
                    tracing::error!(error = %error, "请求处理失败");
                }
                (status, code, error.to_string())
            }
        };

        (status, Json(json!({ "code": code, "message": message }))).into_response()
    }
}

fn classify(error: &ServiceError) -> (StatusCode, &'static str) {
    match error {
        ServiceError::Store(StoreError::NotFound { .. }) => (StatusCode::NOT_FOUND, "not_found"),
        ServiceError::Store(StoreError::Conflict(_)) => (StatusCode::CONFLICT, "conflict"),
        ServiceError::Store(StoreError::Backend(_)) => {
            (StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
        ServiceError::Domain(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid"),
        // 越界改别房的记录是"这条数据你不能这样动"，与"没认出你是谁"是两回事，
        // 所以给 403 而不是 401。
        ServiceError::Admin(AdminError::OutOfBranch) => (StatusCode::FORBIDDEN, "forbidden"),
        ServiceError::Admin(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid"),
        ServiceError::RateLimited(_) => (StatusCode::TOO_MANY_REQUESTS, "rate_limited"),
        ServiceError::Auth(auth) => match auth {
            // 口令错和"没登录"对客户端是同一件事：都得重新登录。
            // 而"用户不存在"绝不能单独成一种状态码，否则它就成了用户名枚举器。
            AuthError::BadCredentials | AuthError::Unauthenticated => {
                (StatusCode::UNAUTHORIZED, "unauthorized")
            }
            AuthError::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
            AuthError::AlreadyInitialized | AuthError::UsernameTaken => {
                (StatusCode::CONFLICT, "conflict")
            }
            AuthError::SetupRequired => (StatusCode::CONFLICT, "conflict"),
            AuthError::RegistrationPending => (StatusCode::FORBIDDEN, "pending"),
            AuthError::RegistrationRejected => (StatusCode::FORBIDDEN, "rejected"),
            AuthError::InvalidRegistrationRole => (StatusCode::UNPROCESSABLE_ENTITY, "invalid"),
            AuthError::NoSuchUser => (StatusCode::NOT_FOUND, "not_found"),
            AuthError::BadReference(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid"),
            AuthError::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        },
    }
}
