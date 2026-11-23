use crate::{
    error::AppError,
    model::{
        api_response::ApiResponse, auth_token::AuthToken, paged_body::PagedBody,
        paged_filter_query_param::PagedFilterQueryParam,
        validated_query_param::ValidatedQueryParam,
    },
};
use axum::{
    extract::{Extension, Path},
    http::StatusCode,
    response::IntoResponse,
};
use blog_app::{
    llm::i_summary_generator::ISummaryGenerator,
    query_service::articles_by_tag::i_articles_by_tag_query_service::{
        ArticlesByTagFilter, IArticlesByTagQueryService,
    },
    service::articles::article_app_service::ArticleAppService,
    service::summaries::summary_app_service::SummaryAppService,
    service::tokens::token_app_service::TokenAppService,
};
use blog_domain::model::{
    articles::{
        i_article_repository::{ArticleFilter, IArticleRepository},
        i_article_summary_repository::IArticleSummaryRepository,
    },
    tags::i_tag_repository::ITagRepository,
    tokens::{i_token_repository::ITokenRepository, token_string::AccessTokenString},
};
use std::sync::Arc;
use uuid::Uuid;

#[tracing::instrument(
    name = "all_my_articles",
    skip(article_app_service, token_app_service, token)
)]
pub async fn all_my_articles<T, U, W>(
    Extension(article_app_service): Extension<Arc<ArticleAppService<T, W>>>,
    Extension(token_app_service): Extension<Arc<TokenAppService<U>>>,
    AuthToken(token): AuthToken<AccessTokenString>,
    ValidatedQueryParam(param): ValidatedQueryParam<PagedFilterQueryParam<ArticleFilter>>,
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

    let mut pagination = param.pagination;
    // To check if there is a next page
    pagination.per_page += 1;

    let (mut articles, total) = article_app_service
        .all_own(
            access_token_data.claims.sub(),
            param.filter,
            pagination.clone(),
        )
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
    name = "find_my_article",
    skip(article_app_service, token_app_service, token)
)]
pub async fn find_my_article<T, U, W>(
    Extension(article_app_service): Extension<Arc<ArticleAppService<T, W>>>,
    Extension(token_app_service): Extension<Arc<TokenAppService<U>>>,
    AuthToken(token): AuthToken<AccessTokenString>,
    Path(article_id): Path<Uuid>,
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

    let article = article_app_service
        .find_own(access_token_data.claims.sub(), article_id)
        .await
        .map_err(AppError::from)?;

    let body = serde_json::to_string(&article).map_err(|e| AppError::Unknown(e.into()))?;
    Ok(ApiResponse::json(StatusCode::OK, body, None))
}

#[tracing::instrument(
    name = "find_my_summary",
    skip(summary_app_service, token_app_service, token)
)]
pub async fn find_my_summary<A, U, S, G>(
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

    let summary = summary_app_service
        .find_own(access_token_data.claims.sub(), article_id)
        .await
        .map_err(AppError::from)?;

    let body = serde_json::to_string(&summary).map_err(|e| AppError::Unknown(e.into()))?;
    Ok(ApiResponse::json(StatusCode::OK, body, None))
}

#[tracing::instrument(
    name = "find_my_articles_by_tag",
    skip(articles_by_tag_query_service, token_app_service, token)
)]
pub async fn find_my_articles_by_tag<T, U>(
    Extension(articles_by_tag_query_service): Extension<Arc<T>>,
    Extension(token_app_service): Extension<Arc<TokenAppService<U>>>,
    AuthToken(token): AuthToken<AccessTokenString>,
    ValidatedQueryParam(query_param): ValidatedQueryParam<
        PagedFilterQueryParam<ArticlesByTagFilter>,
    >,
) -> Result<impl IntoResponse, AppError>
where
    T: IArticlesByTagQueryService,
    U: ITokenRepository,
{
    let access_token_data = token_app_service
        .verify_access_token(token)
        .await
        .map_err(AppError::from)?;

    let mut filter = query_param.filter;
    filter.user_id = Some(access_token_data.claims.sub());
    let mut pagination = query_param.pagination;
    // To check if there is a next page
    pagination.per_page += 1;

    let (mut articles, total) = articles_by_tag_query_service
        .find_article_title_by_tag(filter, pagination.clone())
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
