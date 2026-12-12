//! Shared grammar and theme options for the syntax and Markdown viewers.
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use rich_rust::renderables::Syntax;
use syntect::highlighting::ThemeSet;
use syntect::parsing::SyntaxSet;

#[derive(Clone, Copy)]
enum Catalog {
    Languages,
    Themes,
}

#[derive(Default)]
pub(super) struct Registries {
    pub(super) grammars: Option<Arc<SyntaxSet>>,
    pub(super) themes: Option<Arc<ThemeSet>>,
    catalog: Option<Catalog>,
}

impl Registries {
    /// Consume registry flags in either order. Delay listing until all local
    /// definitions are known, before either viewer opens the input source.
    pub(super) fn parse_option(
        &mut self,
        name: &str,
        attached: Option<&str>,
        args: &mut impl Iterator<Item = OsString>,
    ) -> Result<bool, String> {
        match name {
            "--list-languages" if attached.is_none() => self.catalog = Some(Catalog::Languages),
            "--list-themes" if attached.is_none() => self.catalog = Some(Catalog::Themes),
            "--syntax-dir" | "--theme-dir" => {
                let folder = attached
                    .map(OsString::from)
                    .or_else(|| args.next())
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                    .ok_or_else(|| format!("{name} requires a value"))?;
                if !folder.is_dir() {
                    return Err(format!(
                        "{name} requires a directory, got {}",
                        folder.display()
                    ));
                }
                let context = |error| format!("{name} {}: {error}", folder.display());
                if name == "--syntax-dir" {
                    if self.grammars.is_some() {
                        return Err(format!("specify {name} only once"));
                    }
                    self.grammars =
                        Some(Syntax::load_syntaxes_from_folder(&folder).map_err(context)?);
                } else {
                    if self.themes.is_some() {
                        return Err(format!("specify {name} only once"));
                    }
                    self.themes = Some(Syntax::load_themes_from_folder(&folder).map_err(context)?);
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn catalog(&self) -> Option<String> {
        let mut names = match self.catalog? {
            Catalog::Languages => {
                let mut names = Syntax::available_languages();
                if let Some(set) = &self.grammars {
                    names.extend(set.syntaxes().iter().map(|syntax| syntax.name.clone()));
                }
                names
            }
            Catalog::Themes => {
                let mut names = Syntax::available_themes();
                if let Some(set) = &self.themes {
                    names.extend(set.themes.keys().cloned());
                }
                names
            }
        };
        names.sort();
        names.dedup();
        Some(names.join("\n") + "\n")
    }

    pub(super) fn check_language(&self, flag: &str, language: Option<&str>) -> Result<(), String> {
        if let Some(lexer) = language
            && !self
                .grammars
                .as_ref()
                .is_some_and(|set| set.find_syntax_by_token(lexer).is_some())
            && !Syntax::supports_language(lexer)
        {
            return Err(format!(
                "unknown language {lexer:?} for {flag}. Run {} --list-languages to see available names.",
                env!("CARGO_BIN_NAME")
            ));
        }
        Ok(())
    }

    pub(super) fn check_theme(&self, flag: &str, theme: Option<&str>) -> Result<(), String> {
        if let Some(theme) = theme
            && !self
                .themes
                .as_ref()
                .is_some_and(|set| set.themes.contains_key(theme))
            && !Syntax::supports_theme(theme)
        {
            return Err(format!(
                "unknown theme {theme:?} for {flag}. Run {} --list-themes to see available names.",
                env!("CARGO_BIN_NAME")
            ));
        }
        Ok(())
    }
}
