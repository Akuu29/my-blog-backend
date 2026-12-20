use crate::{
    query_service::article::{
        article_view::ArticleView,
        i_article_query_service::{ArticleFindFilter, ArticleListFilter, IArticleQueryService},
    },
    service::error::UsecaseError,
};
use blog_domain::model::{
    articles::article::ArticleStatus,
    common::{item_count::ItemCount, pagination::Pagination},
};
use uuid::Uuid;

/// Read use cases of articles.
/// They go through the query service and return read models instead of the Article aggregate.
/// Command use cases are in `ArticleCommandAppService`.
pub struct ArticleQueryAppService<T>
where
    T: IArticleQueryService,
{
    article_query_service: T,
}

impl<T> ArticleQueryAppService<T>
where
    T: IArticleQueryService,
{
    pub fn new(article_query_service: T) -> Self {
        Self {
            article_query_service,
        }
    }

    /// Business Rule: Anyone can read published articles
    pub async fn find_published(&self, article_id: Uuid) -> Result<ArticleView, UsecaseError> {
        let filter = ArticleFindFilter {
            status: Some(ArticleStatus::Published),
            ..Default::default()
        };
        Ok(self.article_query_service.find(article_id, filter).await?)
    }

    /// Business Rule: A user can read their own articles regardless of status.
    /// Other users' articles are treated as not found to hide their existence.
    pub async fn find_own(
        &self,
        user_id: Uuid,
        article_id: Uuid,
    ) -> Result<ArticleView, UsecaseError> {
        let filter = ArticleFindFilter {
            user_id: Some(user_id),
            ..Default::default()
        };
        Ok(self.article_query_service.find(article_id, filter).await?)
    }

    /// Business Rule: Anyone can list published articles
    pub async fn all_published(
        &self,
        mut filter: ArticleListFilter,
        pagination: Pagination,
    ) -> Result<(Vec<ArticleView>, ItemCount), UsecaseError> {
        filter.status = Some(ArticleStatus::Published);
        Ok(self.article_query_service.all(filter, pagination).await?)
    }

    /// Business Rule: A user can list their own articles regardless of status
    pub async fn all_own(
        &self,
        user_id: Uuid,
        mut filter: ArticleListFilter,
        pagination: Pagination,
    ) -> Result<(Vec<ArticleView>, ItemCount), UsecaseError> {
        filter.user_id = Some(user_id);
        Ok(self.article_query_service.all(filter, pagination).await?)
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::query_service::error::QueryServiceError;
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};

    /// Records the filters passed to the query service
    #[derive(Clone, Default)]
    struct SpyQueryService {
        find_filter: Arc<Mutex<Option<ArticleFindFilter>>>,
        list_filter: Arc<Mutex<Option<ArticleListFilter>>>,
    }

    #[async_trait]
    impl IArticleQueryService for SpyQueryService {
        async fn find(
            &self,
            _article_id: Uuid,
            filter: ArticleFindFilter,
        ) -> Result<ArticleView, QueryServiceError> {
            *self.find_filter.lock().unwrap() = Some(filter);
            Err(QueryServiceError::NotFound)
        }

        async fn all(
            &self,
            filter: ArticleListFilter,
            _pagination: Pagination,
        ) -> Result<(Vec<ArticleView>, ItemCount), QueryServiceError> {
            *self.list_filter.lock().unwrap() = Some(filter);
            Ok((Vec::new(), ItemCount::new(0)))
        }
    }

    impl SpyQueryService {
        fn received_find(&self) -> ArticleFindFilter {
            self.find_filter.lock().unwrap().take().unwrap()
        }

        fn received_list(&self) -> ArticleListFilter {
            self.list_filter.lock().unwrap().take().unwrap()
        }
    }

    #[tokio::test]
    async fn test_find_published_filters_by_published_status() {
        let spy = SpyQueryService::default();
        let service = ArticleQueryAppService::new(spy.clone());

        let _ = service.find_published(Uuid::new_v4()).await;

        let received = spy.received_find();
        assert_eq!(received.status, Some(ArticleStatus::Published));
        assert_eq!(received.user_id, None);
    }

    #[tokio::test]
    async fn test_find_own_filters_by_owner_only() {
        let spy = SpyQueryService::default();
        let service = ArticleQueryAppService::new(spy.clone());
        let user_id = Uuid::new_v4();

        let _ = service.find_own(user_id, Uuid::new_v4()).await;

        let received = spy.received_find();
        assert_eq!(received.user_id, Some(user_id));
        assert_eq!(received.status, None);
    }

    #[tokio::test]
    async fn test_all_published_forces_published_status() {
        let spy = SpyQueryService::default();
        let service = ArticleQueryAppService::new(spy.clone());

        for status in [None, Some(ArticleStatus::Draft)] {
            let filter = ArticleListFilter {
                status,
                ..Default::default()
            };
            service
                .all_published(filter, Pagination::default())
                .await
                .unwrap();
            assert_eq!(spy.received_list().status, Some(ArticleStatus::Published));
        }
    }

    #[tokio::test]
    async fn test_all_own_overrides_user_id() {
        let spy = SpyQueryService::default();
        let service = ArticleQueryAppService::new(spy.clone());
        let user_id = Uuid::new_v4();

        let filter = ArticleListFilter {
            user_id: Some(Uuid::new_v4()),
            status: Some(ArticleStatus::Draft),
            ..Default::default()
        };
        service
            .all_own(user_id, filter, Pagination::default())
            .await
            .unwrap();

        let received = spy.received_list();
        assert_eq!(received.user_id, Some(user_id));
        assert_eq!(received.status, Some(ArticleStatus::Draft));
    }
}
