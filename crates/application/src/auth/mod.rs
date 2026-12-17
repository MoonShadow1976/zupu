//! 身份与会话。
//!
//! 这一层负责“你是谁”和“你能做什么”，业务用例层对此一无所知——
//! 族谱的用例（录人、记事件）不接收也不判断当前用户，权限由 HTTP 层的守卫统一裁决。
//! 这样换一个后端协议（CLI、gRPC）时，身份逻辑可以整体替换而不碰业务。

pub mod password;
pub mod session;

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde::Serialize;
use thiserror::Error;
use zupu_domain::{DomainError, Role, User, UserId, UserProfile, UserStatus, validate_password};

use crate::error::ServiceError;
use crate::ports::StoreError;

pub use session::SESSION_TTL_SECONDS;

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("用户名或口令不正确")]
    BadCredentials,

    #[error("登录已失效，请重新登录")]
    Unauthenticated,

    #[error("没有权限执行该操作")]
    Forbidden,

    #[error("系统已经初始化过，不能再创建第一个账号")]
    AlreadyInitialized,

    #[error("用户不存在")]
    NoSuchUser,

    #[error("引用的对象不存在：{0}")]
    BadReference(String),

    #[error("这个用户名已经被占用")]
    UsernameTaken,

    #[error("系统尚未初始化，暂时不能注册")]
    SetupRequired,

    #[error("注册申请正在等待管理员审核")]
    RegistrationPending,

    #[error("注册申请未通过，请联系管理员")]
    RegistrationRejected,

    #[error("注册只能申请编辑或只读账号")]
    InvalidRegistrationRole,

    #[error("内部错误：{0}")]
    Internal(String),
}

/// 审计条目：谁在什么时候动了哪个路径。
///
/// 不记请求体——族谱里有生卒、住址这些个人信息，日志越少留越好；
/// 路径本身已经带着实体 id（`/api/persons/12`），足够回溯。
#[derive(Debug, Clone, Serialize)]
pub struct AuditEntry {
    pub at: i64,
    pub username: Option<String>,
    pub method: String,
    pub path: String,
    pub status: u16,
}

#[async_trait]
pub trait AuthStore: Send + Sync + 'static {
    async fn user_count(&self) -> Result<i64, StoreError>;

    /// 返回 (用户, 口令散列)。登录需要散列，其它地方只要用户。
    async fn user_by_username(&self, username: &str) -> Result<Option<(User, String)>, StoreError>;
    async fn user_by_id(&self, id: UserId) -> Result<Option<User>, StoreError>;
    async fn insert_user(
        &self,
        profile: &UserProfile,
        password_hash: &str,
        contact: Option<&str>,
        status: UserStatus,
    ) -> Result<User, StoreError>;
    /// 仅当库里一个账号都没有时插入首个族长；已有账号时返回 None。
    ///
    /// 判空与插入必须在存储层原子完成：两个并发的首次初始化请求不能各建一个族长。
    async fn insert_initial_keeper(
        &self,
        profile: &UserProfile,
        password_hash: &str,
    ) -> Result<Option<User>, StoreError>;
    /// 只返回已激活账号；待审核/被拒的走注册审核接口。
    async fn list_users(&self) -> Result<Vec<User>, StoreError>;
    async fn list_pending_registrations(&self) -> Result<Vec<User>, StoreError>;
    async fn approve_registrations(&self, ids: &[UserId]) -> Result<u64, StoreError>;
    async fn reject_registrations(&self, ids: &[UserId]) -> Result<u64, StoreError>;
    async fn update_password_hash(&self, id: UserId, hash: &str) -> Result<(), StoreError>;
    async fn touch_login(&self, id: UserId, at: i64) -> Result<(), StoreError>;
    /// 把账号绑到某一房（或解除绑定）。
    async fn set_user_branch(
        &self,
        id: UserId,
        branch: Option<zupu_domain::BranchId>,
    ) -> Result<User, StoreError>;

    async fn insert_session(
        &self,
        token: &str,
        user_id: UserId,
        created_at: i64,
        expires_at: i64,
    ) -> Result<(), StoreError>;
    async fn session_user(&self, token: &str, now: i64) -> Result<Option<User>, StoreError>;
    async fn delete_session(&self, token: &str) -> Result<(), StoreError>;
    /// 改口令后要一键踢掉所有旧会话。
    async fn delete_user_sessions(&self, user_id: UserId) -> Result<(), StoreError>;
    async fn purge_sessions(&self, now: i64) -> Result<(), StoreError>;

    async fn record_audit(
        &self,
        at: i64,
        user_id: Option<UserId>,
        method: &str,
        path: &str,
        status: u16,
    ) -> Result<(), StoreError>;
    async fn recent_audit(&self, limit: i64) -> Result<Vec<AuditEntry>, StoreError>;
}

pub struct AuthService {
    store: Arc<dyn AuthStore>,
}

impl AuthService {
    pub fn new(store: Arc<dyn AuthStore>) -> Self {
        Self { store }
    }

    pub async fn setup_required(&self) -> Result<bool, ServiceError> {
        Ok(self.store.user_count().await? == 0)
    }

    /// 首次初始化：建第一个账号，且它必须是族长。
    ///
    /// 在第一个族长出现之前不能开放注册——否则第一个自助注册的人没有管理员可审核。
    pub async fn setup(
        &self,
        mut profile: UserProfile,
        password: &str,
    ) -> Result<(User, String), ServiceError> {
        profile.role = Role::Keeper;
        profile.username = normalize_username(&profile.username);
        profile.display_name = profile.display_name.trim().to_owned();
        profile.validate()?;
        validate_password(password)?;
        let hash = password::hash_password(password)?;
        // 只有存储层的原子「空库才插入」通过时才算初始化成功；再并发也只会有一个赢家。
        let Some(user) = self.store.insert_initial_keeper(&profile, &hash).await? else {
            return Err(AuthError::AlreadyInitialized.into());
        };
        let token = self.issue_session(user.id, session::now()).await?;
        Ok((user, token))
    }

    pub async fn login(
        &self,
        username: &str,
        password: &str,
    ) -> Result<(User, String), ServiceError> {
        let normalized = normalize_username(username);
        let found = self.store.user_by_username(&normalized).await?;

        let Some((user, hash)) = found else {
            // 用户不存在也做一次等价的散列校验：否则"响应快"本身就是用户名是否存在的信号。
            password::verify_password(dummy_hash(), password);
            return Err(AuthError::BadCredentials.into());
        };

        if !password::verify_password(&hash, password) {
            return Err(AuthError::BadCredentials.into());
        }
        // 口令正确后才告诉对方「待审核 / 被拒」，避免用登录接口探测账号状态。
        match user.status {
            UserStatus::Active => {}
            UserStatus::Pending => return Err(AuthError::RegistrationPending.into()),
            UserStatus::Rejected => return Err(AuthError::RegistrationRejected.into()),
        }

        let now = session::now();
        self.store.purge_sessions(now).await?;
        self.store.touch_login(user.id, now).await?;
        let token = self.issue_session(user.id, now).await?;
        Ok((user, token))
    }

    pub async fn logout(&self, token: &str) -> Result<(), ServiceError> {
        self.store.delete_session(token).await?;
        Ok(())
    }

    pub async fn authenticate(&self, token: &str) -> Result<Option<User>, ServiceError> {
        Ok(self.store.session_user(token, session::now()).await?)
    }

    pub async fn create_user(
        &self,
        actor: &User,
        profile: UserProfile,
        password: &str,
        contact: Option<&str>,
    ) -> Result<User, ServiceError> {
        if !actor.profile.role.can_manage_users() {
            return Err(AuthError::Forbidden.into());
        }
        let contact = normalize_contact(contact)?;
        let (user, _) = self
            .insert_account(profile, password, contact, UserStatus::Active)
            .await?;
        Ok(user)
    }

    /// 自助注册：只创建待审核账号，不建立会话；族长在后台批量审核。
    pub async fn register(
        &self,
        mut profile: UserProfile,
        password: &str,
        contact: Option<&str>,
    ) -> Result<User, ServiceError> {
        if self.store.user_count().await? == 0 {
            return Err(AuthError::SetupRequired.into());
        }
        if !matches!(profile.role, Role::Editor | Role::Viewer) {
            return Err(AuthError::InvalidRegistrationRole.into());
        }
        profile.username = normalize_username(&profile.username);
        profile.display_name = profile.display_name.trim().to_owned();
        profile.validate()?;
        validate_password(password)?;
        let contact = normalize_contact(contact)?;
        let (user, _) = self
            .insert_account(profile, password, contact, UserStatus::Pending)
            .await?;
        Ok(user)
    }

    pub async fn list_registrations(&self, actor: &User) -> Result<Vec<User>, ServiceError> {
        if !actor.profile.role.can_manage_users() {
            return Err(AuthError::Forbidden.into());
        }
        Ok(self.store.list_pending_registrations().await?)
    }

    /// 待审核数量；非管理员恒为 0，避免把管理信息泄露给普通用户。
    pub async fn pending_registration_count(&self, actor: &User) -> Result<usize, ServiceError> {
        if !actor.profile.role.can_manage_users() {
            return Ok(0);
        }
        Ok(self.store.list_pending_registrations().await?.len())
    }

    pub async fn approve_registrations(
        &self,
        actor: &User,
        ids: &[UserId],
    ) -> Result<u64, ServiceError> {
        if !actor.profile.role.can_manage_users() {
            return Err(AuthError::Forbidden.into());
        }
        Ok(self.store.approve_registrations(ids).await?)
    }

    pub async fn reject_registrations(
        &self,
        actor: &User,
        ids: &[UserId],
    ) -> Result<u64, ServiceError> {
        if !actor.profile.role.can_manage_users() {
            return Err(AuthError::Forbidden.into());
        }
        Ok(self.store.reject_registrations(ids).await?)
    }

    /// 把账号绑到某一房。只有族长能做，且只能在同一部谱内。
    pub async fn assign_branch(
        &self,
        user_id: UserId,
        branch: Option<zupu_domain::BranchId>,
    ) -> Result<User, ServiceError> {
        Ok(self.store.set_user_branch(user_id, branch).await?)
    }
    pub async fn list_users(&self, actor: &User) -> Result<Vec<User>, ServiceError> {
        if !actor.profile.role.can_manage_users() {
            return Err(AuthError::Forbidden.into());
        }
        Ok(self.store.list_users().await?)
    }

    /// 改自己的口令，并把所有旧会话踢下线，最后发一个新令牌给当前这次操作。
    pub async fn change_password(
        &self,
        actor: &User,
        current_password: &str,
        new_password: &str,
    ) -> Result<String, ServiceError> {
        let Some((user, hash)) = self
            .store
            .user_by_username(&normalize_username(&actor.profile.username))
            .await?
        else {
            return Err(AuthError::NoSuchUser.into());
        };
        if !password::verify_password(&hash, current_password) {
            return Err(AuthError::BadCredentials.into());
        }
        validate_password(new_password)?;

        let new_hash = password::hash_password(new_password)?;
        self.store.update_password_hash(user.id, &new_hash).await?;
        self.store.delete_user_sessions(user.id).await?;

        let now = session::now();
        self.issue_session(user.id, now).await
    }

    async fn insert_account(
        &self,
        mut profile: UserProfile,
        password: &str,
        contact: Option<String>,
        status: UserStatus,
    ) -> Result<(User, Option<String>), ServiceError> {
        profile.username = normalize_username(&profile.username);
        profile.display_name = profile.display_name.trim().to_owned();
        profile.validate()?;
        validate_password(password)?;

        let hash = password::hash_password(password)?;
        let user = match self
            .store
            .insert_user(&profile, &hash, contact.as_deref(), status)
            .await
        {
            Ok(user) => user,
            // 唯一约束冲突在这儿是有意义的业务结果（用户名被占），
            // 不该以 409 "冲突" 的通用面目回到前端。
            // 唯一约束和外键约束在这里都会变成 Conflict，但含义完全不同：
            // 前者是重名，后者是指定的房不存在。按约束内容区分，别让用户去改用户名来修一个不存在的房。
            Err(StoreError::Conflict(detail)) => {
                return Err(if detail.contains("username") {
                    AuthError::UsernameTaken.into()
                } else {
                    AuthError::BadReference(detail).into()
                });
            }
            Err(error) => return Err(error.into()),
        };
        let token = if status == UserStatus::Active {
            Some(self.issue_session(user.id, session::now()).await?)
        } else {
            None
        };
        Ok((user, token))
    }

    async fn issue_session(&self, user_id: UserId, now: i64) -> Result<String, ServiceError> {
        let token = session::new_token()?;
        self.store
            .insert_session(&token, user_id, now, now + session::SESSION_TTL_SECONDS)
            .await?;
        Ok(token)
    }

    pub async fn record_audit(
        &self,
        user_id: Option<UserId>,
        method: &str,
        path: &str,
        status: u16,
    ) -> Result<(), ServiceError> {
        self.store
            .record_audit(session::now(), user_id, method, path, status)
            .await?;
        Ok(())
    }

    pub async fn recent_audit(
        &self,
        actor: &User,
        limit: i64,
    ) -> Result<Vec<AuditEntry>, ServiceError> {
        if !actor.profile.role.can_manage_users() {
            return Err(AuthError::Forbidden.into());
        }
        Ok(self.store.recent_audit(limit.clamp(1, 200)).await?)
    }
}

fn normalize_username(username: &str) -> String {
    username.trim().to_ascii_lowercase()
}

/// 联系方式可选；留空按未填处理。只限制长度，不强行校验邮箱/手机格式：
/// 族人可能留微信、座机或"找某某"，卡格式只会让真正能联系上的信息填不进来。
fn normalize_contact(contact: Option<&str>) -> Result<Option<String>, DomainError> {
    let Some(text) = contact.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    if text.chars().count() > 128 {
        return Err(DomainError::TooLong {
            field: "contact",
            max: 128,
        });
    }
    Ok(Some(text.to_owned()))
}

/// 一个固定口令的散列，用来在"用户不存在"时也消耗同等时间。
fn dummy_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| password::hash_password("timing-equalizer").unwrap_or_default())
}
