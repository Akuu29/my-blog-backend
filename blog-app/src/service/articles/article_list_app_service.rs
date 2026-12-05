use crate::query_service::{
    article_list::{
        article_list_dto::ArticleListItem,
        i_article_list_query_service::{ArticleListFilter, IArticleListQueryService},
    },
    error::QueryServiceError,
};
use blog_domain::model::{
    articles::article::ArticleStatus,
    common::{item_count::ItemCount, pagination::Pagination},
};
use uuid::Uuid;

pub struct ArticleListAppService<Q>
where
    Q: IArticleListQueryService,
{
    article_list_query_service: Q,
}

impl<Q> ArticleListAppService<Q>
where
    Q: IArticleListQueryService,
{
    pub fn new(article_list_query_service: Q) -> Self {
        Self {
            article_list_query_service,
        }
    }

    /// Business Rule: Anyone can list published articles
    pub async fn all_published(
        &self,
        mut filter: ArticleListFilter,
        pagination: Pagination,
    ) -> Result<(Vec<ArticleListItem>, ItemCount), QueryServiceError> {
        filter.status = Some(ArticleStatus::Published);
        self.article_list_query_service
            .all(filter, pagination)
            .await
    }

    /// Business Rule: A user can list their own articles regardless of status
    pub async fn all_own(
        &self,
        user_id: Uuid,
        mut filter: ArticleListFilter,
        pagination: Pagination,
    ) -> Result<(Vec<ArticleListItem>, ItemCount), QueryServiceError> {
        filter.user_id = Some(user_id);
        self.article_list_query_service
            .all(filter, pagination)
            .await
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};

    /// Records the filter passed to the query service
    #[derive(Clone, Default)]
    struct SpyQueryService {
        filter: Arc<Mutex<Option<ArticleListFilter>>>,
    }

    #[async_trait]
    impl IArticleListQueryService for SpyQueryService {
        async fn all(
            &self,
            filter: ArticleListFilter,
            _pagination: Pagination,
        ) -> Result<(Vec<ArticleListItem>, ItemCount), QueryServiceError> {
            *self.filter.lock().unwrap() = Some(filter);
            Ok((Vec::new(), ItemCount::new(0)))
        }
    }

    impl SpyQueryService {
        fn received(&self) -> ArticleListFilter {
            self.filter.lock().unwrap().take().unwrap()
        }
    }

    #[tokio::test]
    async fn test_all_published_forces_published_status() {
        let spy = SpyQueryService::default();
        let service = ArticleListAppService::new(spy.clone());

        for status in [None, Some(ArticleStatus::Draft)] {
            let filter = ArticleListFilter {
                status,
                ..Default::default()
            };
            service
                .all_published(filter, Pagination::default())
                .await
                .unwrap();
            assert_eq!(spy.received().status, Some(ArticleStatus::Published));
        }
    }

    #[tokio::test]
    async fn test_all_own_overrides_user_id() {
        let spy = SpyQueryService::default();
        let service = ArticleListAppService::new(spy.clone());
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

        let received = spy.received();
        assert_eq!(received.user_id, Some(user_id));
        assert_eq!(received.status, Some(ArticleStatus::Draft));
    }
}
