use std::{path::Path, sync::Arc};

use gpui::{App, AppContext};
use zcv_language::LanguageRegistry;
use zcv_workspace::{ItemHandle, PreviewDocument, PreviewProvider};

use crate::markdown::view::MarkdownPreviewView;

pub(crate) struct MarkdownPreviewProvider {
    pub(crate) language_registry: Arc<LanguageRegistry>,
}

impl PreviewProvider for MarkdownPreviewProvider {
    fn supports(&self, path: &Path, _cx: &App) -> bool {
        self.language_registry
            .language_for_file(path, None)
            .is_some_and(|language| language.name() == "Markdown")
    }

    fn create(&self, document: PreviewDocument, cx: &mut App) -> Box<dyn ItemHandle> {
        Box::new(cx.new(|cx| MarkdownPreviewView::new(document, cx)))
    }
}

#[cfg(test)]
#[path = "tests/provider_tests.rs"]
mod tests;
