use crate::{
    error::AppError,
    model::{
        api_response::ApiResponse, auth_token::AuthToken, paged_body::PagedBody,
        paged_filter_query_param::PagedFilterQueryParam, validated_json::ValidatedJson,
        validated_query_param::ValidatedQueryParam,
    },
};
use axum::{
    extract::{Extension, Json, Path},
    http::StatusCode,
    response::IntoResponse,
};

use blog_app::{
    llm::i_summary_generator::ISummaryGenerator,
    query_service::article::i_article_query_service::{ArticleListFilter, IArticleQueryService},
    service::articles::{ArticleCommandAppService, ArticleQueryAppService},
    service::summaries::summary_app_service::SummaryAppService,
    service::tokens::token_app_service::TokenAppService,
};
use blog_domain::model::{
    articles::{
        article::{ArticleStatus, NewArticle, UpdateArticle},
        article_summary::SummaryLanguage,
        i_article_repository::IArticleRepository,
        i_article_summary_repository::IArticleSummaryRepository,
    },
    tags::i_tag_repository::ITagRepository,
    tokens::{i_token_repository::ITokenRepository, token_string::AccessTokenString},
};
use serde::Deserialize;
use std::sync::Arc;
use uuid::Uuid;
use validator::Validate;

#[derive(Debug, Deserialize, Validate)]
pub(crate) struct SummaryQueryParam {
    lang: Option<SummaryLanguage>,
    locale: Option<String>,
}

/// Public endpoints only serve published articles.
/// Non-published statuses are available on the `/me` endpoints.
fn validate_published_only(status: Option<ArticleStatus>) -> Result<(), AppError> {
    match status {
        None | Some(ArticleStatus::Published) => Ok(()),
        Some(status) => Err(AppError::ValidationFailed(format!(
            "status `{}` is not available on public endpoints, use /me/articles instead",
            status
        ))),
    }
}

#[tracing::instrument(
    name = "create_article",
    skip(article_command_app_service, token_app_service, token)
)]
pub async fn create_article<T, U, W>(
    Extension(article_command_app_service): Extension<Arc<ArticleCommandAppService<T, W>>>,
    Extension(token_app_service): Extension<Arc<TokenAppService<U>>>,
    AuthToken(token): AuthToken<AccessTokenString>,
    ValidatedJson(payload): ValidatedJson<NewArticle>,
) -> Result<impl IntoResponse, AppError>
where
    T: IArticleRepository,
    U: ITokenRepository,
    W: ITagRepository,
{
    let access_token_data = token_app_service
        .verify_access_token(token)
        .await
        .map_err(AppError::from)?;

    let article = article_command_app_service
        .create(access_token_data.claims.sub(), payload)
        .await
        .map_err(AppError::from)?;

    let body = serde_json::to_string(&article).map_err(|e| AppError::Unknown(e.into()))?;
    Ok(ApiResponse::json(StatusCode::CREATED, body, None))
}

#[tracing::instrument(name = "find_article", skip(article_query_app_service))]
pub async fn find_article<Q>(
    Extension(article_query_app_service): Extension<Arc<ArticleQueryAppService<Q>>>,
    Path(article_id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError>
where
    Q: IArticleQueryService,
{
    let article = article_query_app_service
        .find_published(article_id)
        .await
        .map_err(AppError::from)?;

    let body = serde_json::to_string(&article).map_err(|e| AppError::Unknown(e.into()))?;
    Ok(ApiResponse::json(StatusCode::OK, body, None))
}

#[tracing::instrument(name = "all_articles", skip(article_query_app_service))]
pub async fn all_articles<Q>(
    Extension(article_query_app_service): Extension<Arc<ArticleQueryAppService<Q>>>,
    ValidatedQueryParam(param): ValidatedQueryParam<PagedFilterQueryParam<ArticleListFilter>>,
) -> Result<impl IntoResponse, AppError>
where
    Q: IArticleQueryService,
{
    validate_published_only(param.filter.status)?;

    let mut pagination = param.pagination;
    // To check if there is a next page
    pagination.per_page += 1;

    let (mut articles, total) = article_query_app_service
        .all_published(param.filter, pagination.clone())
        .await
        .map_err(AppError::from)?;

    let has_next = articles.len() == pagination.per_page as usize;
    if has_next {
        articles.pop();
    }
    let next_cursor = articles.last().map(|article| article.id).or(None);
    let paged_body = PagedBody::new(articles, next_cursor, has_next, total.value());

    let body = serde_json::to_string(&paged_body).map_err(|e| AppError::Unknown(e.into()))?;
    Ok(ApiResponse::json(StatusCode::OK, body, None))
}

#[tracing::instrument(
    name = "update_article",
    skip(article_command_app_service, token_app_service, token)
)]
pub async fn update_article<T, U, W>(
    Extension(article_command_app_service): Extension<Arc<ArticleCommandAppService<T, W>>>,
    Extension(token_app_service): Extension<Arc<TokenAppService<U>>>,
    Path(article_id): Path<Uuid>,
    AuthToken(token): AuthToken<AccessTokenString>,
    ValidatedJson(payload): ValidatedJson<UpdateArticle>,
) -> Result<impl IntoResponse, AppError>
where
    T: IArticleRepository,
    U: ITokenRepository,
    W: ITagRepository,
{
    let access_token_data = token_app_service
        .verify_access_token(token)
        .await
        .map_err(AppError::from)?;

    let user_id = access_token_data.claims.sub();

    let article = article_command_app_service
        .update_with_auth(user_id, article_id, payload)
        .await
        .map_err(AppError::from)?;

    let body = serde_json::to_string(&article).map_err(|e| AppError::Unknown(e.into()))?;
    Ok(ApiResponse::json(StatusCode::OK, body, None))
}

#[tracing::instrument(
    name = "delete_article",
    skip(article_command_app_service, token_app_service, token)
)]
pub async fn delete_article<T, U, V>(
    Extension(article_command_app_service): Extension<Arc<ArticleCommandAppService<T, V>>>,
    Extension(token_app_service): Extension<Arc<TokenAppService<U>>>,
    AuthToken(token): AuthToken<AccessTokenString>,
    Path(article_id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError>
where
    T: IArticleRepository,
    U: ITokenRepository,
    V: ITagRepository,
{
    let access_token_data = token_app_service
        .verify_access_token(token)
        .await
        .map_err(AppError::from)?;

    let user_id = access_token_data.claims.sub();

    article_command_app_service
        .delete_with_auth(user_id, article_id)
        .await
        .map(|_| ApiResponse::<()>::new(StatusCode::NO_CONTENT, None, None))
        .map_err(AppError::from)?;

    Ok(ApiResponse::<()>::new(StatusCode::NO_CONTENT, None, None))
}

#[tracing::instrument(
    name = "attach_tags",
    skip(article_command_app_service, token_app_service, token)
)]
pub async fn attach_tags<T, U, V>(
    Extension(token_app_service): Extension<Arc<TokenAppService<T>>>,
    Extension(article_command_app_service): Extension<Arc<ArticleCommandAppService<U, V>>>,
    AuthToken(token): AuthToken<AccessTokenString>,
    Path(article_id): Path<Uuid>,
    Json(tag_ids): Json<Vec<Uuid>>,
) -> Result<impl IntoResponse, AppError>
where
    T: ITokenRepository,
    U: IArticleRepository,
    V: ITagRepository,
{
    let access_token_data = token_app_service
        .verify_access_token(token)
        .await
        .map_err(AppError::from)?;

    let user_id = access_token_data.claims.sub();

    article_command_app_service
        .attach_tags_with_auth(user_id, article_id, tag_ids)
        .await
        .map_err(AppError::from)?;

    Ok(ApiResponse::<()>::new(StatusCode::OK, None, None))
}

#[tracing::instrument(
    name = "generate_summary",
    skip(summary_app_service, token_app_service, token)
)]
pub async fn generate_summary<A, U, S, G>(
    Extension(summary_app_service): Extension<Arc<SummaryAppService<A, S, G>>>,
    Extension(token_app_service): Extension<Arc<TokenAppService<U>>>,
    AuthToken(token): AuthToken<AccessTokenString>,
    Path(article_id): Path<Uuid>,
    ValidatedQueryParam(params): ValidatedQueryParam<SummaryQueryParam>,
) -> Result<impl IntoResponse, AppError>
where
    A: IArticleRepository,
    U: ITokenRepository,
    S: IArticleSummaryRepository,
    G: ISummaryGenerator,
{
    let access_token_data = token_app_service
        .verify_access_token(token)
        .await
        .map_err(AppError::from)?;

    let summary = summary_app_service
        .generate_with_auth(
            access_token_data.claims.sub(),
            article_id,
            params.lang.unwrap_or(SummaryLanguage::En),
            params.locale,
        )
        .await
        .map_err(AppError::from)?;

    let body = serde_json::to_string(&summary).map_err(|e| AppError::Unknown(e.into()))?;
    Ok(ApiResponse::json(StatusCode::OK, body, None))
}

#[tracing::instrument(name = "find_summary", skip(summary_app_service))]
pub async fn find_summary<A, U, S, G>(
    Extension(summary_app_service): Extension<Arc<SummaryAppService<A, S, G>>>,
    Path(article_id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError>
where
    A: IArticleRepository,
    U: ITokenRepository,
    S: IArticleSummaryRepository,
    G: ISummaryGenerator,
{
    let summary = summary_app_service
        .find_published(article_id)
        .await
        .map_err(AppError::from)?;

    let body = serde_json::to_string(&summary).map_err(|e| AppError::Unknown(e.into()))?;
    Ok(ApiResponse::json(StatusCode::OK, body, None))
}

#[tracing::instrument(
    name = "delete_summary",
    skip(summary_app_service, token_app_service, token)
)]
pub async fn delete_summary<A, U, S, G>(
    Extension(summary_app_service): Extension<Arc<SummaryAppService<A, S, G>>>,
    Extension(token_app_service): Extension<Arc<TokenAppService<U>>>,
    AuthToken(token): AuthToken<AccessTokenString>,
    Path(article_id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError>
where
    A: IArticleRepository,
    U: ITokenRepository,
    S: IArticleSummaryRepository,
    G: ISummaryGenerator,
{
    let access_token_data = token_app_service
        .verify_access_token(token)
        .await
        .map_err(AppError::from)?;

    summary_app_service
        .delete_with_auth(access_token_data.claims.sub(), article_id)
        .await
        .map_err(AppError::from)?;

    Ok(ApiResponse::<()>::new(StatusCode::NO_CONTENT, None, None))
}

#[cfg(test)]
mod test {
    use super::*;
    use blog_app::query_service::article::i_article_query_service::ArticleSort;

    fn parse_list_query(query: &str) -> PagedFilterQueryParam<ArticleListFilter> {
        // same config as ValidatedQueryParam
        serde_qs::Config::new(5, false)
            .deserialize_str(query)
            .unwrap()
    }

    #[test]
    fn test_list_query_parses_all_filters() {
        let tag1 = Uuid::new_v4();
        let tag2 = Uuid::new_v4();
        let param = parse_list_query(&format!(
            "tagIds[0]={}&tagIds[1]={}&titleContains=rust&createdFrom=2026-10-01T00:00:00%2B09:00&createdTo=2026-11-01T00:00:00Z&sort=updated_desc&perPage=10",
            tag1, tag2
        ));
        assert_eq!(param.filter.tag_ids, vec![tag1, tag2]);
        assert_eq!(param.filter.title_contains.as_deref(), Some("rust"));
        assert_eq!(
            param.filter.created_from.unwrap().to_rfc3339(),
            "2026-10-01T00:00:00+09:00"
        );
        assert_eq!(
            param.filter.created_to.unwrap().to_rfc3339(),
            "2026-11-01T00:00:00+00:00"
        );
        assert_eq!(param.filter.sort, ArticleSort::UpdatedDesc);
        assert_eq!(param.pagination.per_page, 10);
    }

    #[test]
    fn test_list_query_defaults() {
        let param = parse_list_query("");
        assert!(param.filter.tag_ids.is_empty());
        assert_eq!(param.filter.sort, ArticleSort::CreatedDesc);
    }

    #[test]
    fn test_validate_published_only_accepts_published_or_none() {
        assert!(validate_published_only(None).is_ok());
        assert!(validate_published_only(Some(ArticleStatus::Published)).is_ok());
    }

    #[test]
    fn test_validate_published_only_rejects_non_published() {
        for status in [
            ArticleStatus::Draft,
            ArticleStatus::Private,
            ArticleStatus::Deleted,
        ] {
            assert!(matches!(
                validate_published_only(Some(status)),
                Err(AppError::ValidationFailed(_))
            ));
        }
    }
}
