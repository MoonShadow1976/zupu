//! 反馈建议箱。
//!
//! 游客可提，所以频率限制放在应用层：按客户端每小时最多 5 条，写入前先数最近一小时的记录。
//! 这是防刷，不是安全边界——真正防垃圾内容靠族长审核与拒绝。

use std::time::{SystemTime, UNIX_EPOCH};

use zupu_domain::{DomainError, Feedback, FeedbackId, FeedbackStatus};

use super::ZupuService;
use crate::error::ServiceError;

pub const FEEDBACK_WINDOW_SECONDS: i64 = 3600;
pub const FEEDBACK_MAX_PER_WINDOW: i64 = 5;
const MAX_CONTENT_CHARS: usize = 2000;
const MAX_CONTACT_CHARS: usize = 128;
const MAX_PAGE_CHARS: usize = 512;
const MAX_REPLY_CHARS: usize = 2000;

impl ZupuService {
    pub async fn submit_feedback(
        &self,
        content: String,
        contact: Option<String>,
        page: Option<String>,
        client_key: &str,
    ) -> Result<Feedback, ServiceError> {
        let content = content.trim().to_owned();
        if content.is_empty() {
            return Err(DomainError::Blank { field: "content" }.into());
        }
        ensure_limit(&content, "content", MAX_CONTENT_CHARS)?;
        let contact = clean(contact);
        ensure_optional_limit(contact.as_deref(), "contact", MAX_CONTACT_CHARS)?;
        let page = clean(page);
        ensure_optional_limit(page.as_deref(), "page", MAX_PAGE_CHARS)?;

        let client_key = if client_key.trim().is_empty() {
            "unknown"
        } else {
            client_key
        };
        let now = unix_now();
        // 存储层在 BEGIN IMMEDIATE 事务里数最近记录并插入；并发请求不会同时穿过上限。
        let Some(feedback) = self
            .store
            .insert_feedback(
                &content,
                contact.as_deref(),
                page.as_deref(),
                client_key,
                now - FEEDBACK_WINDOW_SECONDS,
                FEEDBACK_MAX_PER_WINDOW,
            )
            .await?
        else {
            return Err(ServiceError::RateLimited(
                "提交太频繁，每小时最多 5 条，请稍后再试".to_owned(),
            ));
        };
        Ok(feedback)
    }

    pub async fn feedback_list(&self) -> Result<Vec<Feedback>, ServiceError> {
        Ok(self.store.list_feedback().await?)
    }

    /// 单条处理：`reply = None` 保留原回复；`Some("")` 表示清空；其余覆盖。
    pub async fn update_feedback(
        &self,
        id: FeedbackId,
        status: FeedbackStatus,
        reply: Option<String>,
    ) -> Result<Feedback, ServiceError> {
        let reply = normalize_reply(reply)?;
        Ok(self
            .store
            .update_feedback(id, status, reply.as_deref())
            .await?)
    }

    pub async fn batch_update_feedback(
        &self,
        ids: &[FeedbackId],
        status: FeedbackStatus,
        reply: Option<String>,
    ) -> Result<u64, ServiceError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let reply = normalize_reply(reply)?;
        Ok(self
            .store
            .batch_update_feedback(ids, status, reply.as_deref())
            .await?)
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn clean(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// 回复三态转成 Store 约定：None 保留，Some("") 清空，Some(text) 覆盖。
fn normalize_reply(reply: Option<String>) -> Result<Option<String>, DomainError> {
    let Some(text) = reply else {
        return Ok(None);
    };
    let text = text.trim().to_owned();
    ensure_limit(&text, "reply", MAX_REPLY_CHARS)?;
    Ok(Some(text))
}

fn ensure_limit(value: &str, field: &'static str, max: usize) -> Result<(), DomainError> {
    if value.chars().count() > max {
        return Err(DomainError::TooLong { field, max });
    }
    Ok(())
}

fn ensure_optional_limit(
    value: Option<&str>,
    field: &'static str,
    max: usize,
) -> Result<(), DomainError> {
    if let Some(text) = value {
        ensure_limit(text, field, max)?;
    }
    Ok(())
}
