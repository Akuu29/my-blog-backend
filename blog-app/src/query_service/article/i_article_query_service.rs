use crate::query_service::{article::article_view::ArticleView, error::QueryServiceError};
use async_trait::async_trait;
use blog_domain::model::{
    articles::article::ArticleStatus,
    common::{item_count::ItemCount, pagination::Pagination},
};
use serde::Deserialize;
use sqlx::types::chrono::{DateTime, FixedOffset};
use uuid::Uuid;
use validator::{Validate, ValidationError};

#[derive(Debug, Default, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArticleSort {
    #[default]
    CreatedDesc,
    CreatedAsc,
    UpdatedDesc,
}

/// All conditions are combined with AND.
#[derive(Debug, Default, Deserialize, Validate)]
#[validate(schema(function = "validate_created_range"))]
#[serde(rename_all = "camelCase")]
pub struct ArticleListFilter {
    pub user_id: Option<Uuid>,
    pub status: Option<ArticleStatus>,
    pub category_id: Option<Uuid>,
    /// Matches articles that have any of the tags. Empty means no tag condition.
    #[serde(default)]
    pub tag_ids: Vec<Uuid>,
    #[validate(length(max = 100, message = "title_contains length must be 100 or less"))]
    pub title_contains: Option<String>,
    /// Inclusive lower bound of created_at
    pub created_from: Option<DateTime<FixedOffset>>,
    /// Exclusive upper bound of created_at
    pub created_to: Option<DateTime<FixedOffset>>,
    #[serde(default)]
    pub sort: ArticleSort,
}

/// Conditions for finding a single article.
/// An article that does not match is treated as not found.
#[derive(Debug, Default, Clone)]
pub struct ArticleFindFilter {
    pub user_id: Option<Uuid>,
    pub status: Option<ArticleStatus>,
}

fn validate_created_range(filter: &ArticleListFilter) -> Result<(), ValidationError> {
    if let (Some(from), Some(to)) = (filter.created_from, filter.created_to) {
        if from >= to {
            let mut err = ValidationError::new("created_range_invalid");
            err.message = Some("created_from must be earlier than created_to".into());
            return Err(err);
        }
    }

    Ok(())
}

#[async_trait]
pub trait IArticleQueryService: Clone + std::marker::Send + std::marker::Sync + 'static {
    async fn find(
        &self,
        article_id: Uuid,
        filter: ArticleFindFilter,
    ) -> Result<ArticleView, QueryServiceError>;
    async fn all(
        &self,
        filter: ArticleListFilter,
        pagination: Pagination,
    ) -> Result<(Vec<ArticleView>, ItemCount), QueryServiceError>;
}

#[cfg(test)]
mod test {
    use super::*;

    fn datetime(s: &str) -> DateTime<FixedOffset> {
        DateTime::parse_from_rfc3339(s).unwrap()
    }

    #[test]
    fn test_created_range_accepts_from_before_to() {
        let filter = ArticleListFilter {
            created_from: Some(datetime("2026-10-01T00:00:00+09:00")),
            created_to: Some(datetime("2026-11-01T00:00:00+09:00")),
            ..Default::default()
        };
        assert!(filter.validate().is_ok());
    }

    #[test]
    fn test_created_range_rejects_from_not_before_to() {
        let filter = ArticleListFilter {
            created_from: Some(datetime("2026-11-01T00:00:00+09:00")),
            created_to: Some(datetime("2026-11-01T00:00:00+09:00")),
            ..Default::default()
        };
        assert!(filter.validate().is_err());
    }

    #[test]
    fn test_created_range_accepts_one_side_only() {
        let filter = ArticleListFilter {
            created_from: Some(datetime("2026-11-01T00:00:00Z")),
            ..Default::default()
        };
        assert!(filter.validate().is_ok());
    }
}
