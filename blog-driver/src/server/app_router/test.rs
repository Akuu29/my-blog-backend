//! Router-level tests for the article visibility rules of public (`/articles`) and
//! owner (`/me/articles`) endpoints, and for creating / renaming tags and categories. They run against a real database:
//! `cargo test -p blog-driver --features database-test`

use super::AppRouter;
use crate::server::app_state::AppState;
use axum::{
    Extension, Router,
    body::{Body, to_bytes},
    http::{
        Method, Request, StatusCode,
        header::{AUTHORIZATION, CONTENT_TYPE},
    },
};
use axum_extra::extract::cookie::Key;
use blog_adapter::{
    config::FirebaseConfig,
    db::{
        article_summaries::article_summary_repository::ArticleSummaryRepository,
        articles::article_repository::ArticleRepository,
        categories::category_repository::CategoryRepository,
        query_service::{
            article::article_query_service::ArticleQueryService,
            tags_attached_article::tags_attached_article_query_service::TagsAttachedArticleQueryService,
        },
        tags::tag_repository::TagRepository,
    },
    idp::tokens::token_repository::TokenRepository,
};
use blog_app::{
    config::TokenConfig,
    llm::{error::SummaryGeneratorError, i_summary_generator::ISummaryGenerator},
    service::{
        articles::{ArticleCommandAppService, ArticleQueryAppService},
        categories::category_app_service::CategoryAppService,
        summaries::summary_app_service::SummaryAppService,
        tags::tag_app_service::TagAppService,
        tokens::token_app_service::TokenAppService,
    },
};
use blog_domain::model::{
    articles::{article::ArticleStatus, article_summary::SummaryLanguage},
    users::user::User,
};
use dotenv::dotenv;
use serde_json::Value;
use sqlx::PgPool;
use std::{collections::HashSet, sync::Arc};
use tower::ServiceExt;
use uuid::Uuid;

const INVALID_TOKEN: &str = "invalid.access.token";

/// Summary generation is not exercised by these tests
#[derive(Clone)]
struct StubSummaryGenerator;

#[axum::async_trait]
impl ISummaryGenerator for StubSummaryGenerator {
    async fn generate(
        &self,
        _title: &str,
        _body: &str,
        _lang: SummaryLanguage,
        _locale: Option<&str>,
    ) -> Result<String, SummaryGeneratorError> {
        Ok(String::new())
    }
}

/// Articles owned by one test user
struct UserArticles {
    user_id: Uuid,
    published_id: Uuid,
    draft_id: Uuid,
    tag_id: Uuid,
}

/// Two users ("me" and "other") with a published and a draft article each.
/// Every article is tagged and has a summary. All rows are removed on drop.
struct Fixture {
    pool: PgPool,
    router: Router,
    me: UserArticles,
    other: UserArticles,
    my_token: String,
    runtime_handle: tokio::runtime::Handle,
}

impl Fixture {
    async fn new() -> Self {
        dotenv().ok();
        let database_url = std::env::var("DATABASE_URL").expect("undefined DATABASE_URL");
        let pool = PgPool::connect(&database_url)
            .await
            .expect("failed to connect to database");

        let token_app_service = TokenAppService::new(
            TokenRepository::new(
                reqwest::Client::new(),
                FirebaseConfig {
                    jwks_url: "http://localhost/unused".to_string(),
                },
            ),
            TokenConfig {
                access_token_secret_key: "test-access-secret".to_string(),
                refresh_token_secret_key: "test-refresh-secret".to_string(),
                firebase_project_id: "test-project".to_string(),
                audience: "test-audience".to_string(),
                issuer: "test-issuer".to_string(),
            },
        );

        let me_user = insert_user(&pool, "vt-me").await;
        let other_user = insert_user(&pool, "vt-other").await;
        let my_token = token_app_service
            .generate_access_token(&me_user)
            .expect("failed to generate access token");

        // build the guard first so that rows are cleaned up even if setup fails midway
        let mut fixture = Self {
            pool: pool.clone(),
            router: build_router(pool.clone(), token_app_service),
            me: UserArticles::empty(me_user.id),
            other: UserArticles::empty(other_user.id),
            my_token,
            runtime_handle: tokio::runtime::Handle::current(),
        };
        fixture.me = insert_user_articles(&pool, me_user.id).await;
        fixture.other = insert_user_articles(&pool, other_user.id).await;
        fixture
    }

    async fn get(&self, uri: &str, token: Option<&str>) -> (StatusCode, Value) {
        let mut request = Request::builder().uri(uri);
        if let Some(token) = token {
            request = request.header(AUTHORIZATION, format!("Bearer {}", token));
        }

        self.send(request.body(Body::empty()).unwrap()).await
    }

    /// Send `{"name": name}` as "me"
    async fn send_name(&self, method: Method, uri: &str, name: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(AUTHORIZATION, format!("Bearer {}", self.my_token))
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::json!({ "name": name }).to_string()))
            .unwrap();
        self.send(request).await
    }

    async fn send(&self, request: Request<Body>) -> (StatusCode, Value) {
        let response = self.router.clone().oneshot(request).await.unwrap();

        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, body)
    }

    fn my_token(&self) -> Option<&str> {
        Some(&self.my_token)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let pool = self.pool.clone();
        let user_ids = vec![self.me.user_id, self.other.user_id];
        let handle = self.runtime_handle.clone();

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tokio::task::block_in_place(|| {
                handle.block_on(async move {
                    // article_summaries are removed by ON DELETE CASCADE
                    let queries = [
                        "DELETE FROM tagged_articles WHERE article_id IN (SELECT id FROM articles WHERE user_id = ANY($1))",
                        "DELETE FROM articles WHERE user_id = ANY($1)",
                        "DELETE FROM tags WHERE user_id = ANY($1)",
                        "DELETE FROM categories WHERE user_id = ANY($1)",
                        "DELETE FROM users WHERE id = ANY($1)",
                    ];
                    for query in queries {
                        let _ = sqlx::query(query).bind(&user_ids).execute(&pool).await;
                    }
                });
            });
        }));
    }
}

impl UserArticles {
    fn empty(user_id: Uuid) -> Self {
        Self {
            user_id,
            published_id: Uuid::nil(),
            draft_id: Uuid::nil(),
            tag_id: Uuid::nil(),
        }
    }
}

fn build_router(pool: PgPool, token_app_service: TokenAppService<TokenRepository>) -> Router {
    let article_command_app_service = Arc::new(ArticleCommandAppService::new(
        ArticleRepository::new(pool.clone()),
        TagRepository::new(pool.clone()),
    ));
    let article_query_app_service = Arc::new(ArticleQueryAppService::new(
        ArticleQueryService::new(pool.clone()),
    ));
    let summary_app_service = Arc::new(SummaryAppService::new(
        ArticleRepository::new(pool.clone()),
        ArticleSummaryRepository::new(pool.clone()),
        StubSummaryGenerator,
    ));

    let me_router = AppRouter::create_me_router::<
        TokenRepository,
        ArticleRepository,
        ArticleQueryService,
        ArticleSummaryRepository,
        StubSummaryGenerator,
    >(
        article_query_app_service.clone(),
        summary_app_service.clone(),
    );
    let articles_router = AppRouter::create_articles_router::<
        TokenRepository,
        ArticleRepository,
        ArticleQueryService,
        TagRepository,
        ArticleSummaryRepository,
        StubSummaryGenerator,
    >(
        article_command_app_service,
        article_query_app_service,
        summary_app_service,
    );

    let category_router = AppRouter::create_category_router::<TokenRepository, CategoryRepository>(
        CategoryAppService::new(CategoryRepository::new(pool.clone())),
    );
    let tag_router = AppRouter::create_tag_router::<
        TokenRepository,
        TagRepository,
        TagsAttachedArticleQueryService,
    >(TagsAttachedArticleQueryService::new(pool.clone()));
    let tag_app_service = Arc::new(TagAppService::new(TagRepository::new(pool)));

    Router::new()
        .nest("/articles", articles_router)
        .nest("/me", me_router)
        .nest("/categories", category_router)
        .nest("/tags", tag_router)
        .layer(Extension(tag_app_service))
        .layer(Extension(Arc::new(token_app_service)))
        .with_state(AppState::new(Key::from(&[0u8; 64])))
}

async fn insert_user(pool: &PgPool, name: &str) -> User {
    sqlx::query_as::<_, User>("INSERT INTO users (name) VALUES ($1) RETURNING *")
        .bind(name)
        .fetch_one(pool)
        .await
        .expect("failed to insert user")
}

async fn insert_user_articles(pool: &PgPool, user_id: Uuid) -> UserArticles {
    let tag_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO tags (name, user_id) VALUES ($1, $2) RETURNING id",
    )
    // tag names are limited to 15 characters
    .bind(format!("vt-{}", &Uuid::new_v4().simple().to_string()[..12]))
    .bind(user_id)
    .fetch_one(pool)
    .await
    .expect("failed to insert tag");

    let published_id = insert_article(pool, user_id, tag_id, ArticleStatus::Published).await;
    let draft_id = insert_article(pool, user_id, tag_id, ArticleStatus::Draft).await;

    UserArticles {
        user_id,
        published_id,
        draft_id,
        tag_id,
    }
}

async fn insert_article(pool: &PgPool, user_id: Uuid, tag_id: Uuid, status: ArticleStatus) -> Uuid {
    let article_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO articles (title, body, status, user_id) VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(format!("visibility test {}", status))
    .bind("body")
    .bind(status)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .expect("failed to insert article");

    sqlx::query("INSERT INTO tagged_articles (article_id, tag_id) VALUES ($1, $2)")
        .bind(article_id)
        .bind(tag_id)
        .execute(pool)
        .await
        .expect("failed to tag article");

    sqlx::query("INSERT INTO article_summaries (article_id, content) VALUES ($1, $2)")
        .bind(article_id)
        .bind("summary")
        .execute(pool)
        .await
        .expect("failed to insert summary");

    article_id
}

/// Collect article ids from a paged response body
fn item_ids(body: &Value) -> HashSet<Uuid> {
    body["items"]
        .as_array()
        .expect("items is not an array")
        .iter()
        .map(|item| Uuid::parse_str(item["id"].as_str().unwrap()).unwrap())
        .collect()
}

// ---- public endpoints (/articles) ----
#[tokio::test(flavor = "multi_thread")]
async fn test_public_find_published_article_without_token() {
    let f = Fixture::new().await;
    let (status, body) = f
        .get(&format!("/articles/{}", f.other.published_id), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], f.other.published_id.to_string());
    assert_eq!(body["tags"][0]["id"], f.other.tag_id.to_string());
    assert!(body["category"].is_null());
}

#[tokio::test(flavor = "multi_thread")]
async fn test_public_find_draft_is_not_found_even_for_owner() {
    let f = Fixture::new().await;
    let uri = format!("/articles/{}", f.me.draft_id);
    assert_eq!(f.get(&uri, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(f.get(&uri, f.my_token()).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn test_public_endpoint_ignores_invalid_token() {
    let f = Fixture::new().await;
    let (status, _) = f
        .get(
            &format!("/articles/{}", f.other.published_id),
            Some(INVALID_TOKEN),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn test_public_list_rejects_non_published_status() {
    let f = Fixture::new().await;
    for status in ["draft", "private", "deleted"] {
        let (code, _) = f.get(&format!("/articles?status={}", status), None).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "status={}", status);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn test_public_list_returns_only_published() {
    let f = Fixture::new().await;
    for query in ["", "&status=published"] {
        let (status, body) = f
            .get(&format!("/articles?userId={}{}", f.me.user_id, query), None)
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(item_ids(&body), HashSet::from([f.me.published_id]));
        assert_eq!(body["total"], 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn test_public_list_by_tag_rejects_non_published_status() {
    let f = Fixture::new().await;
    let (status, _) = f
        .get(
            &format!("/articles?tagIds[0]={}&status=private", f.me.tag_id),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn test_public_list_by_tag_returns_only_published() {
    let f = Fixture::new().await;
    let (status, body) = f
        .get(
            &format!(
                "/articles?tagIds[0]={}&tagIds[1]={}",
                f.me.tag_id, f.other.tag_id
            ),
            f.my_token(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        item_ids(&body),
        HashSet::from([f.me.published_id, f.other.published_id])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn test_public_list_embeds_tags() {
    let f = Fixture::new().await;
    let (status, body) = f
        .get(&format!("/articles?userId={}", f.me.user_id), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let item = &body["items"][0];
    assert_eq!(item["tags"][0]["id"], f.me.tag_id.to_string());
    assert!(item["category"].is_null());
}

#[tokio::test(flavor = "multi_thread")]
async fn test_removed_by_tag_endpoints_are_gone() {
    let f = Fixture::new().await;
    let tag_query = format!("tags?tagIds[0]={}", f.me.tag_id);
    let (status, _) = f.get(&format!("/articles/{}", tag_query), None).await;
    // `/articles/tags` is now matched by `/articles/:article_id` and rejected as an invalid id
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = f
        .get(&format!("/me/articles/{}", tag_query), f.my_token())
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn test_public_summary_of_draft_is_not_found() {
    let f = Fixture::new().await;
    let (status, _) = f
        .get(&format!("/articles/{}/summary", f.other.draft_id), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = f
        .get(&format!("/articles/{}/summary", f.other.published_id), None)
        .await;
    assert_eq!(status, StatusCode::OK);
}

// ---- owner endpoints (/me/articles) ----
#[tokio::test(flavor = "multi_thread")]
async fn test_me_requires_valid_token() {
    let f = Fixture::new().await;
    let uris = [
        "/me/articles".to_string(),
        format!("/me/articles?tagIds[0]={}", f.me.tag_id),
        format!("/me/articles/{}", f.me.draft_id),
        format!("/me/articles/{}/summary", f.me.draft_id),
    ];
    for uri in &uris {
        for token in [None, Some(INVALID_TOKEN)] {
            let (status, _) = f.get(uri, token).await;
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "uri={} token={:?}",
                uri,
                token
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn test_me_list_returns_all_own_articles() {
    let f = Fixture::new().await;
    let (status, body) = f.get("/me/articles", f.my_token()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        item_ids(&body),
        HashSet::from([f.me.published_id, f.me.draft_id])
    );

    let (_, body) = f.get("/me/articles?status=draft", f.my_token()).await;
    assert_eq!(item_ids(&body), HashSet::from([f.me.draft_id]));
}

#[tokio::test(flavor = "multi_thread")]
async fn test_me_list_ignores_user_id_param() {
    let f = Fixture::new().await;
    let (status, body) = f
        .get(
            &format!("/me/articles?userId={}", f.other.user_id),
            f.my_token(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        item_ids(&body),
        HashSet::from([f.me.published_id, f.me.draft_id])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn test_me_find_own_draft() {
    let f = Fixture::new().await;
    let (status, body) = f
        .get(&format!("/me/articles/{}", f.me.draft_id), f.my_token())
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], f.me.draft_id.to_string());
    assert_eq!(body["tags"][0]["id"], f.me.tag_id.to_string());
}

#[tokio::test(flavor = "multi_thread")]
async fn test_me_find_other_users_article_is_not_found() {
    let f = Fixture::new().await;
    for article_id in [f.other.published_id, f.other.draft_id] {
        let (status, _) = f
            .get(&format!("/me/articles/{}", article_id), f.my_token())
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn test_me_list_by_tag_returns_only_own_articles() {
    let f = Fixture::new().await;
    let (status, body) = f
        .get(
            &format!(
                "/me/articles?tagIds[0]={}&tagIds[1]={}&userId={}",
                f.me.tag_id, f.other.tag_id, f.other.user_id
            ),
            f.my_token(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        item_ids(&body),
        HashSet::from([f.me.published_id, f.me.draft_id])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn test_me_summary_of_own_draft_and_other_users_article() {
    let f = Fixture::new().await;
    let (status, _) = f
        .get(
            &format!("/me/articles/{}/summary", f.me.draft_id),
            f.my_token(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = f
        .get(
            &format!("/me/articles/{}/summary", f.other.published_id),
            f.my_token(),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ---- tags / categories ----

#[tokio::test(flavor = "multi_thread")]
async fn test_rename_tag() {
    let f = Fixture::new().await;
    let uri = format!("/tags/{}", f.me.tag_id);

    let (status, body) = f.send_name(Method::PATCH, &uri, "renamed").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], f.me.tag_id.to_string());
    assert_eq!(body["name"], "renamed");

    // renaming to the current name is not a conflict
    let (status, _) = f.send_name(Method::PATCH, &uri, "renamed").await;
    assert_eq!(status, StatusCode::OK);

    // an empty name is rejected
    let (status, _) = f.send_name(Method::PATCH, &uri, "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn test_rename_tag_requires_ownership() {
    let f = Fixture::new().await;

    let uri = format!("/tags/{}", f.other.tag_id);
    let (status, _) = f.send_name(Method::PATCH, &uri, "renamed").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let uri = format!("/tags/{}", Uuid::new_v4());
    let (status, _) = f.send_name(Method::PATCH, &uri, "renamed").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn test_duplicate_tag_name_is_conflict() {
    let f = Fixture::new().await;
    assert_duplicate_name_is_conflict(&f, "/tags").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn test_duplicate_category_name_is_conflict() {
    let f = Fixture::new().await;
    assert_duplicate_name_is_conflict(&f, "/categories").await;
}

async fn assert_duplicate_name_is_conflict(f: &Fixture, uri: &str) {
    let (status, _) = f.send_name(Method::POST, uri, "first").await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, second) = f.send_name(Method::POST, uri, "second").await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = f.send_name(Method::POST, uri, "first").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    let second_uri = format!("{}/{}", uri, second["id"].as_str().unwrap());
    let (status, body) = f.send_name(Method::PATCH, &second_uri, "first").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // names are case-sensitive
    let (status, _) = f.send_name(Method::PATCH, &second_uri, "First").await;
    assert_eq!(status, StatusCode::OK);
}
