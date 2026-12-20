use async_trait::async_trait;
use blog_app::query_service::{
    article::{
        article_view::{ArticleCategoryRef, ArticleTagRef, ArticleView},
        i_article_query_service::{
            ArticleFindFilter, ArticleListFilter, ArticleSort, IArticleQueryService,
        },
    },
    error::QueryServiceError,
};
use blog_domain::model::{
    articles::article::ArticleStatus,
    common::{item_count::ItemCount, pagination::Pagination},
};
use sqlx::{
    FromRow,
    query_builder::QueryBuilder,
    types::chrono::{DateTime, Local},
};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct ArticleQueryService {
    pool: sqlx::PgPool,
}

#[derive(FromRow)]
struct ArticleViewRow {
    id: Uuid,
    user_id: Uuid,
    title: Option<String>,
    body: Option<String>,
    status: ArticleStatus,
    category_id: Option<Uuid>,
    category_name: Option<String>,
    created_at: DateTime<Local>,
    updated_at: DateTime<Local>,
}

#[derive(FromRow)]
struct ArticleTagRow {
    article_id: Uuid,
    id: Uuid,
    name: String,
}

/// Select clause shared by find and all. Conditions are appended after `WHERE TRUE`.
const SELECT_ARTICLE_VIEW: &str = r#"
    SELECT
        a.id,
        a.user_id,
        a.title,
        a.body,
        a.status,
        a.category_id,
        c.name AS category_name,
        a.created_at,
        a.updated_at
    FROM articles AS a
    LEFT JOIN categories AS c ON c.id = a.category_id
    WHERE TRUE
"#;

/// Escape LIKE wildcards so that the input is matched literally.
/// Backslash is the default escape character in both PostgreSQL and CockroachDB.
fn escape_like(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for c in input.chars() {
        if matches!(c, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// (sort column, cursor comparison operator, order direction)
fn sort_spec(sort: ArticleSort) -> (&'static str, &'static str, &'static str) {
    match sort {
        ArticleSort::CreatedDesc => ("created_at", "<", "DESC"),
        ArticleSort::CreatedAsc => ("created_at", ">", "ASC"),
        ArticleSort::UpdatedDesc => ("updated_at", "<", "DESC"),
    }
}

impl ArticleQueryService {
    pub fn new(pool: sqlx::PgPool) -> Self {
        Self { pool }
    }

    /// push article where conditions to the query builder.
    /// the query must already contain a WHERE clause.
    fn push_article_condition(
        &self,
        qb: &mut QueryBuilder<'_, sqlx::Postgres>,
        filter: &ArticleListFilter,
    ) {
        if let Some(user_id) = filter.user_id {
            qb.push(" AND a.user_id = ").push_bind(user_id);
        }
        if let Some(status) = filter.status {
            qb.push(" AND a.status = ").push_bind(status);
        }
        if let Some(category_id) = filter.category_id {
            qb.push(" AND a.category_id = ").push_bind(category_id);
        }
        if !filter.tag_ids.is_empty() {
            qb.push(
                " AND EXISTS (SELECT 1 FROM tagged_articles AS ta WHERE ta.article_id = a.id AND ta.tag_id = ANY(",
            )
            .push_bind(filter.tag_ids.clone())
            .push("))");
        }
        if let Some(title_contains) = &filter.title_contains {
            qb.push(" AND a.title ILIKE ")
                .push_bind(format!("%{}%", escape_like(title_contains)));
        }
        if let Some(created_from) = filter.created_from {
            qb.push(" AND a.created_at >= ").push_bind(created_from);
        }
        if let Some(created_to) = filter.created_to {
            qb.push(" AND a.created_at < ").push_bind(created_to);
        }
    }

    /// find tags attached to the articles, grouped by article id
    async fn find_tags(
        &self,
        article_ids: Vec<Uuid>,
    ) -> Result<HashMap<Uuid, Vec<ArticleTagRef>>, QueryServiceError> {
        let mut tags: HashMap<Uuid, Vec<ArticleTagRef>> = HashMap::new();
        if article_ids.is_empty() {
            return Ok(tags);
        }

        let rows = sqlx::query_as::<_, ArticleTagRow>(
            r#"
            SELECT
                ta.article_id,
                t.id,
                t.name
            FROM tagged_articles AS ta
            JOIN tags AS t ON t.id = ta.tag_id
            WHERE ta.article_id = ANY($1)
            ORDER BY t.name, t.id
            "#,
        )
        .bind(article_ids)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| QueryServiceError::Unknown(Box::new(e)))?;

        for row in rows {
            tags.entry(row.article_id).or_default().push(ArticleTagRef {
                id: row.id,
                name: row.name,
            });
        }

        Ok(tags)
    }

    /// convert rows to views with their tags
    async fn into_views(
        &self,
        rows: Vec<ArticleViewRow>,
    ) -> Result<Vec<ArticleView>, QueryServiceError> {
        // find tags of the articles in a single query to avoid N+1
        let mut tags = self
            .find_tags(rows.iter().map(|row| row.id).collect())
            .await?;

        let views = rows
            .into_iter()
            .map(|row| ArticleView {
                category: row
                    .category_id
                    .zip(row.category_name)
                    .map(|(id, name)| ArticleCategoryRef { id, name }),
                tags: tags.remove(&row.id).unwrap_or_default(),
                id: row.id,
                user_id: row.user_id,
                title: row.title,
                body: row.body,
                status: row.status,
                category_id: row.category_id,
                created_at: row.created_at,
                updated_at: row.updated_at,
            })
            .collect();

        Ok(views)
    }
}

#[async_trait]
impl IArticleQueryService for ArticleQueryService {
    async fn find(
        &self,
        article_id: Uuid,
        filter: ArticleFindFilter,
    ) -> Result<ArticleView, QueryServiceError> {
        let mut qb = QueryBuilder::new(SELECT_ARTICLE_VIEW);
        qb.push(" AND a.id = ").push_bind(article_id);

        if let Some(user_id) = filter.user_id {
            qb.push(" AND a.user_id = ").push_bind(user_id);
        }
        if let Some(status) = filter.status {
            qb.push(" AND a.status = ").push_bind(status);
        }

        let row = qb
            .build_query_as::<ArticleViewRow>()
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| QueryServiceError::Unknown(Box::new(e)))?
            .ok_or(QueryServiceError::NotFound)?;

        let mut views = self.into_views(vec![row]).await?;
        Ok(views.remove(0))
    }

    async fn all(
        &self,
        filter: ArticleListFilter,
        pagination: Pagination,
    ) -> Result<(Vec<ArticleView>, ItemCount), QueryServiceError> {
        let (sort_column, cursor_operator, direction) = sort_spec(filter.sort);

        // find articles
        let mut qb = QueryBuilder::new(SELECT_ARTICLE_VIEW);

        // build conditions
        self.push_article_condition(&mut qb, &filter);

        /*
        build paginated conditions.
        cursor, offset can only be used once,
        because each is validated to prevent conflicts.
        */
        if let Some(cursor) = pagination.cursor {
            // get the sort key of the article with the given id
            let cursor_key = sqlx::query_scalar::<_, DateTime<Local>>(&format!(
                "SELECT {} FROM articles WHERE id = $1",
                sort_column
            ))
            .bind(cursor)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| QueryServiceError::Unknown(Box::new(e)))?;

            let cursor_key = cursor_key.ok_or(QueryServiceError::InvalidCursor)?;
            qb.push(format!(
                " AND (a.{}, a.id) {} (",
                sort_column, cursor_operator
            ))
            .push_bind(cursor_key)
            .push(", ")
            .push_bind(cursor)
            .push(")");
        }

        qb.push(format!(
            " ORDER BY a.{} {}, a.id {}",
            sort_column, direction, direction
        ));

        if let Some(offset) = pagination.offset {
            qb.push(" OFFSET ").push_bind(offset);
        }

        qb.push(" LIMIT ").push_bind(pagination.per_page);

        let rows = qb
            .build_query_as::<ArticleViewRow>()
            .fetch_all(&self.pool)
            .await
            .map_err(|e| QueryServiceError::Unknown(Box::new(e)))?;

        let articles = self.into_views(rows).await?;

        // count total articles
        let mut qb = QueryBuilder::new(
            r#"
            SELECT COUNT(*)
            FROM articles AS a
            WHERE TRUE
            "#,
        );

        // build conditions
        self.push_article_condition(&mut qb, &filter);

        let total = qb
            .build_query_as::<ItemCount>()
            .fetch_one(&self.pool)
            .await
            .map_err(|e| QueryServiceError::Unknown(Box::new(e)))?;

        Ok((articles, total))
    }
}

#[cfg(test)]
mod unit_test {
    use super::*;

    #[test]
    fn test_escape_like_escapes_wildcards_and_backslash() {
        assert_eq!(escape_like("100%"), "100\\%");
        assert_eq!(escape_like("snake_case"), "snake\\_case");
        assert_eq!(escape_like("a\\b"), "a\\\\b");
        assert_eq!(escape_like("plain"), "plain");
    }
}

#[cfg(test)]
#[cfg(feature = "database-test")]
mod test {
    use super::*;
    use dotenv::dotenv;
    use serial_test::serial;
    use sqlx::PgPool;

    /// A test user with their own categories, tags and articles. All rows are removed on drop.
    struct Fixture {
        pool: PgPool,
        query_service: ArticleQueryService,
        user_id: Uuid,
        runtime_handle: tokio::runtime::Handle,
    }

    impl Fixture {
        async fn new() -> Self {
            dotenv().ok();
            let database_url = std::env::var("DATABASE_URL").expect("undefined DATABASE_URL");
            let pool = PgPool::connect(&database_url)
                .await
                .expect("failed to connect to database");

            let user_id =
                sqlx::query_scalar::<_, Uuid>("INSERT INTO users (name) VALUES ($1) RETURNING id")
                    .bind("al-test")
                    .fetch_one(&pool)
                    .await
                    .expect("failed to insert user");

            Self {
                query_service: ArticleQueryService::new(pool.clone()),
                pool,
                user_id,
                runtime_handle: tokio::runtime::Handle::current(),
            }
        }

        async fn insert_category(&self) -> Uuid {
            sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO categories (name, user_id) VALUES ($1, $2) RETURNING id",
            )
            .bind(short_name("al-c"))
            .bind(self.user_id)
            .fetch_one(&self.pool)
            .await
            .expect("failed to insert category")
        }

        async fn insert_tag(&self) -> Uuid {
            sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO tags (name, user_id) VALUES ($1, $2) RETURNING id",
            )
            .bind(short_name("al-t"))
            .bind(self.user_id)
            .fetch_one(&self.pool)
            .await
            .expect("failed to insert tag")
        }

        async fn insert_article(
            &self,
            title: &str,
            status: ArticleStatus,
            category_id: Option<Uuid>,
            tag_ids: &[Uuid],
            created_at: &str,
        ) -> Uuid {
            let article_id = sqlx::query_scalar::<_, Uuid>(
                r#"
                INSERT INTO articles (title, body, status, category_id, user_id, created_at, updated_at)
                VALUES ($1, 'body', $2, $3, $4, $5::TIMESTAMPTZ, $5::TIMESTAMPTZ)
                RETURNING id
                "#,
            )
            .bind(title)
            .bind(status)
            .bind(category_id)
            .bind(self.user_id)
            .bind(created_at)
            .fetch_one(&self.pool)
            .await
            .expect("failed to insert article");

            for tag_id in tag_ids {
                sqlx::query("INSERT INTO tagged_articles (article_id, tag_id) VALUES ($1, $2)")
                    .bind(article_id)
                    .bind(tag_id)
                    .execute(&self.pool)
                    .await
                    .expect("failed to tag article");
            }

            article_id
        }

        async fn touch(&self, article_id: Uuid, updated_at: &str) {
            sqlx::query("UPDATE articles SET updated_at = $1::TIMESTAMPTZ WHERE id = $2")
                .bind(updated_at)
                .bind(article_id)
                .execute(&self.pool)
                .await
                .expect("failed to update article");
        }

        /// list the test user's articles
        async fn ids(&self, filter: ArticleListFilter, pagination: Pagination) -> Vec<Uuid> {
            let (articles, _) = self
                .query_service
                .all(
                    ArticleListFilter {
                        user_id: Some(self.user_id),
                        ..filter
                    },
                    pagination,
                )
                .await
                .unwrap();
            articles.into_iter().map(|a| a.id).collect()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let pool = self.pool.clone();
            let user_id = self.user_id;
            let handle = self.runtime_handle.clone();

            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                tokio::task::block_in_place(|| {
                    handle.block_on(async move {
                        let queries = [
                            "DELETE FROM tagged_articles WHERE article_id IN (SELECT id FROM articles WHERE user_id = $1)",
                            "DELETE FROM articles WHERE user_id = $1",
                            "DELETE FROM tags WHERE user_id = $1",
                            "DELETE FROM categories WHERE user_id = $1",
                            "DELETE FROM users WHERE id = $1",
                        ];
                        for query in queries {
                            let _ = sqlx::query(query).bind(user_id).execute(&pool).await;
                        }
                    });
                });
            }));
        }
    }

    /// names of categories and tags are limited to 15 characters
    fn short_name(prefix: &str) -> String {
        format!("{}-{}", prefix, &Uuid::new_v4().simple().to_string()[..10])
    }

    fn datetime(s: &str) -> sqlx::types::chrono::DateTime<sqlx::types::chrono::FixedOffset> {
        sqlx::types::chrono::DateTime::parse_from_rfc3339(s).unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn test_embeds_category_and_tags() {
        let f = Fixture::new().await;
        let category_id = f.insert_category().await;
        let tag1 = f.insert_tag().await;
        let tag2 = f.insert_tag().await;
        let with_both = f
            .insert_article(
                "with both",
                ArticleStatus::Published,
                Some(category_id),
                &[tag1, tag2],
                "2026-10-01T00:00:00Z",
            )
            .await;
        let with_none = f
            .insert_article(
                "with none",
                ArticleStatus::Published,
                None,
                &[],
                "2026-10-02T00:00:00Z",
            )
            .await;

        let (articles, total) = f
            .query_service
            .all(
                ArticleListFilter {
                    user_id: Some(f.user_id),
                    ..Default::default()
                },
                Pagination::default(),
            )
            .await
            .unwrap();

        assert_eq!(total.value(), 2);
        let article = articles.iter().find(|a| a.id == with_both).unwrap();
        assert_eq!(article.category.as_ref().unwrap().id, category_id);
        let mut tag_ids: Vec<Uuid> = article.tags.iter().map(|t| t.id).collect();
        tag_ids.sort();
        let mut expected = vec![tag1, tag2];
        expected.sort();
        assert_eq!(tag_ids, expected);

        let article = articles.iter().find(|a| a.id == with_none).unwrap();
        assert!(article.category.is_none());
        assert!(article.tags.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn test_combines_all_conditions_with_and() {
        let f = Fixture::new().await;
        let category_id = f.insert_category().await;
        let tag = f.insert_tag().await;
        let other_tag = f.insert_tag().await;

        let matched = f
            .insert_article(
                "rust tips",
                ArticleStatus::Published,
                Some(category_id),
                &[tag],
                "2026-10-15T00:00:00Z",
            )
            .await;
        // each of the following misses exactly one condition
        for (title, status, category, tags, created_at) in [
            (
                "rust draft",
                ArticleStatus::Draft,
                Some(category_id),
                vec![tag],
                "2026-10-15T00:00:00Z",
            ),
            (
                "rust no category",
                ArticleStatus::Published,
                None,
                vec![tag],
                "2026-10-15T00:00:00Z",
            ),
            (
                "rust other tag",
                ArticleStatus::Published,
                Some(category_id),
                vec![other_tag],
                "2026-10-15T00:00:00Z",
            ),
            (
                "go tips",
                ArticleStatus::Published,
                Some(category_id),
                vec![tag],
                "2026-10-15T00:00:00Z",
            ),
            (
                "rust september",
                ArticleStatus::Published,
                Some(category_id),
                vec![tag],
                "2026-09-30T23:59:59Z",
            ),
            (
                "rust november",
                ArticleStatus::Published,
                Some(category_id),
                vec![tag],
                "2026-11-01T00:00:00Z",
            ),
        ] {
            f.insert_article(title, status, category, &tags, created_at)
                .await;
        }

        let filter = ArticleListFilter {
            status: Some(ArticleStatus::Published),
            category_id: Some(category_id),
            tag_ids: vec![tag],
            title_contains: Some("RUST".to_string()),
            created_from: Some(datetime("2026-10-01T00:00:00Z")),
            created_to: Some(datetime("2026-11-01T00:00:00Z")),
            ..Default::default()
        };
        let (articles, total) = f
            .query_service
            .all(
                ArticleListFilter {
                    user_id: Some(f.user_id),
                    ..filter
                },
                Pagination::default(),
            )
            .await
            .unwrap();

        assert_eq!(
            articles.iter().map(|a| a.id).collect::<Vec<_>>(),
            vec![matched]
        );
        assert_eq!(total.value(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn test_tag_ids_match_any_tag() {
        let f = Fixture::new().await;
        let tag1 = f.insert_tag().await;
        let tag2 = f.insert_tag().await;
        let a1 = f
            .insert_article(
                "t1",
                ArticleStatus::Published,
                None,
                &[tag1],
                "2026-10-01T00:00:00Z",
            )
            .await;
        let a2 = f
            .insert_article(
                "t2",
                ArticleStatus::Published,
                None,
                &[tag2],
                "2026-10-02T00:00:00Z",
            )
            .await;
        f.insert_article(
            "none",
            ArticleStatus::Published,
            None,
            &[],
            "2026-10-03T00:00:00Z",
        )
        .await;

        let ids = f
            .ids(
                ArticleListFilter {
                    tag_ids: vec![tag1, tag2],
                    ..Default::default()
                },
                Pagination::default(),
            )
            .await;
        assert_eq!(ids, vec![a2, a1]);

        // empty tag_ids means no tag condition
        let ids = f
            .ids(ArticleListFilter::default(), Pagination::default())
            .await;
        assert_eq!(ids.len(), 3);
    }

    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn test_title_contains_matches_wildcards_literally() {
        let f = Fixture::new().await;
        let percent = f
            .insert_article(
                "100% rust",
                ArticleStatus::Published,
                None,
                &[],
                "2026-10-01T00:00:00Z",
            )
            .await;
        f.insert_article(
            "100 rust",
            ArticleStatus::Published,
            None,
            &[],
            "2026-10-02T00:00:00Z",
        )
        .await;
        let underscore = f
            .insert_article(
                "snake_case",
                ArticleStatus::Published,
                None,
                &[],
                "2026-10-03T00:00:00Z",
            )
            .await;
        f.insert_article(
            "snakeXcase",
            ArticleStatus::Published,
            None,
            &[],
            "2026-10-04T00:00:00Z",
        )
        .await;

        for (keyword, expected) in [("100%", percent), ("e_c", underscore)] {
            let ids = f
                .ids(
                    ArticleListFilter {
                        title_contains: Some(keyword.to_string()),
                        ..Default::default()
                    },
                    Pagination::default(),
                )
                .await;
            assert_eq!(ids, vec![expected], "keyword={}", keyword);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn test_sort_and_cursor() {
        let f = Fixture::new().await;
        let a1 = f
            .insert_article(
                "a1",
                ArticleStatus::Published,
                None,
                &[],
                "2026-10-01T00:00:00Z",
            )
            .await;
        let a2 = f
            .insert_article(
                "a2",
                ArticleStatus::Published,
                None,
                &[],
                "2026-10-02T00:00:00Z",
            )
            .await;
        let a3 = f
            .insert_article(
                "a3",
                ArticleStatus::Published,
                None,
                &[],
                "2026-10-03T00:00:00Z",
            )
            .await;
        // a1 is the most recently updated
        f.touch(a1, "2026-10-10T00:00:00Z").await;

        for (sort, expected) in [
            (ArticleSort::CreatedDesc, vec![a3, a2, a1]),
            (ArticleSort::CreatedAsc, vec![a1, a2, a3]),
            (ArticleSort::UpdatedDesc, vec![a1, a3, a2]),
        ] {
            let filter = || ArticleListFilter {
                sort,
                ..Default::default()
            };
            let ids = f.ids(filter(), Pagination::default()).await;
            assert_eq!(ids, expected, "sort={:?}", sort);

            // the next page starts right after the cursor in the same order
            let ids = f
                .ids(
                    filter(),
                    Pagination {
                        cursor: Some(expected[0]),
                        ..Pagination::default()
                    },
                )
                .await;
            assert_eq!(ids, expected[1..].to_vec(), "sort={:?} with cursor", sort);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn test_find_embeds_category_and_tags() {
        let f = Fixture::new().await;
        let category_id = f.insert_category().await;
        let tag = f.insert_tag().await;
        let article_id = f
            .insert_article(
                "find",
                ArticleStatus::Published,
                Some(category_id),
                &[tag],
                "2026-10-01T00:00:00Z",
            )
            .await;

        let article = f
            .query_service
            .find(article_id, ArticleFindFilter::default())
            .await
            .unwrap();

        assert_eq!(article.id, article_id);
        assert_eq!(article.category.unwrap().id, category_id);
        assert_eq!(
            article.tags.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![tag]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn test_find_not_matching_filter_is_not_found() {
        let f = Fixture::new().await;
        let draft_id = f
            .insert_article(
                "draft",
                ArticleStatus::Draft,
                None,
                &[],
                "2026-10-01T00:00:00Z",
            )
            .await;

        for filter in [
            ArticleFindFilter {
                status: Some(ArticleStatus::Published),
                ..Default::default()
            },
            ArticleFindFilter {
                user_id: Some(Uuid::new_v4()),
                ..Default::default()
            },
        ] {
            let result = f.query_service.find(draft_id, filter).await;
            assert!(matches!(result, Err(QueryServiceError::NotFound)));
        }

        let result = f
            .query_service
            .find(Uuid::new_v4(), ArticleFindFilter::default())
            .await;
        assert!(matches!(result, Err(QueryServiceError::NotFound)));
    }

    #[tokio::test(flavor = "multi_thread")]
    #[serial]
    async fn test_unknown_cursor_is_invalid() {
        let f = Fixture::new().await;
        let result = f
            .query_service
            .all(
                ArticleListFilter::default(),
                Pagination {
                    cursor: Some(Uuid::new_v4()),
                    ..Pagination::default()
                },
            )
            .await;
        assert!(matches!(result, Err(QueryServiceError::InvalidCursor)));
    }
}
