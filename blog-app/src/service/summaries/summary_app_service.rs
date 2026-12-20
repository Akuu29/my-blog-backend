use crate::{llm::i_summary_generator::ISummaryGenerator, service::error::UsecaseError};
use blog_domain::{
    model::articles::{
        article::ArticleStatus,
        article_summary::{ArticleSummary, NewArticleSummary, SummaryLanguage},
        i_article_repository::{ArticleFilter, IArticleRepository},
        i_article_summary_repository::IArticleSummaryRepository,
    },
    service::articles::ArticleService,
};
use uuid::Uuid;

pub struct SummaryAppService<A, S, G>
where
    A: IArticleRepository,
    S: IArticleSummaryRepository,
    G: ISummaryGenerator,
{
    article_repository: A,
    article_service: ArticleService<A>,
    summary_repository: S,
    summary_generator: G,
}

impl<A, S, G> SummaryAppService<A, S, G>
where
    A: IArticleRepository,
    S: IArticleSummaryRepository,
    G: ISummaryGenerator,
{
    pub fn new(article_repository: A, summary_repository: S, summary_generator: G) -> Self {
        let article_service = ArticleService::new(article_repository.clone());
        Self {
            article_repository,
            article_service,
            summary_repository,
            summary_generator,
        }
    }

    pub async fn generate_with_auth(
        &self,
        user_id: Uuid,
        article_id: Uuid,
        lang: SummaryLanguage,
        locale: Option<String>,
    ) -> Result<ArticleSummary, UsecaseError> {
        let article = self
            .article_service
            .verify_ownership(article_id, user_id)
            .await?;

        if !matches!(
            article.status,
            ArticleStatus::Published | ArticleStatus::Private
        ) {
            return Err(UsecaseError::ValidationFailed(
                "summary can only be generated for published or private articles".to_string(),
            ));
        }

        let title = article
            .title
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| UsecaseError::ValidationFailed("article title is empty".to_string()))?;

        let body = article
            .body
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| UsecaseError::ValidationFailed("article body is empty".to_string()))?;

        let content = self
            .summary_generator
            .generate(title, body, lang, locale.as_deref())
            .await?;

        let summary = self
            .summary_repository
            .upsert(
                article_id,
                NewArticleSummary {
                    content,
                    lang,
                    locale,
                },
            )
            .await?;

        Ok(summary)
    }

    /// Business Rule: Anyone can read summaries of published articles
    pub async fn find_published(&self, article_id: Uuid) -> Result<ArticleSummary, UsecaseError> {
        let article_filter = ArticleFilter {
            status: Some(ArticleStatus::Published),
            ..Default::default()
        };
        self.article_repository
            .find(article_id, article_filter)
            .await?;

        let summary = self.summary_repository.find(article_id).await?;
        Ok(summary)
    }

    /// Business Rule: A user can read summaries of their own articles regardless of status
    pub async fn find_own(
        &self,
        user_id: Uuid,
        article_id: Uuid,
    ) -> Result<ArticleSummary, UsecaseError> {
        let article_filter = ArticleFilter {
            user_id: Some(user_id),
            ..Default::default()
        };
        self.article_repository
            .find(article_id, article_filter)
            .await?;

        let summary = self.summary_repository.find(article_id).await?;
        Ok(summary)
    }

    pub async fn delete_with_auth(
        &self,
        user_id: Uuid,
        article_id: Uuid,
    ) -> Result<(), UsecaseError> {
        self.article_service
            .verify_ownership(article_id, user_id)
            .await?;

        self.summary_repository.delete(article_id).await?;

        Ok(())
    }
}
