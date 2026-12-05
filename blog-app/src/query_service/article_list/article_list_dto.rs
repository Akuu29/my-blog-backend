use blog_domain::model::articles::article::ArticleStatus;
use serde::Serialize;
use sqlx::types::chrono::{DateTime, Local};
use uuid::Uuid;

/// An article in the article list, with its category and tags embedded
/// so that clients do not need to fetch them per article.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ArticleListItem {
    pub id: Uuid,
    pub user_id: Uuid,
    pub title: Option<String>,
    pub body: Option<String>,
    pub status: ArticleStatus,
    pub category_id: Option<Uuid>,
    pub category: Option<ArticleCategoryRef>,
    pub tags: Vec<ArticleTagRef>,
    pub created_at: DateTime<Local>,
    pub updated_at: DateTime<Local>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ArticleCategoryRef {
    pub id: Uuid,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ArticleTagRef {
    pub id: Uuid,
    pub name: String,
}
