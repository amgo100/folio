//! The font settings a host chooses (SPEC §2.5): where the font cache is
//! and whether system fonts are discovered.

use std::path::PathBuf;

use crate::cache::FontCache;
use crate::discover::{SystemFont, system_fonts};

/// Where a compiler takes fonts from besides the bundled families and the
/// project's font directory, which every setting keeps (SPEC §2.5): the
/// font cache that `folio.lock`'s fonts are found in and stored to, and
/// whether the fonts installed on the machine are discovered.
///
/// The default is the command line's: the cache in its default directory
/// ([`FontCache::default_dir`]) and system fonts discovered. A host that
/// embeds the compiler chooses its own: a cache in its own data folder,
/// and no system fonts, so that a document looks the same on every
/// machine that runs it ([`FontSettings::isolated`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct FontSettings {
    cache: Option<FontCache>,
    system_fonts: bool,
}

impl Default for FontSettings {
    fn default() -> Self {
        Self {
            cache: FontCache::default_dir().map(FontCache::new),
            system_fonts: true,
        }
    }
}

impl FontSettings {
    /// No font cache and no system fonts: only the bundled families and
    /// the project's fonts. [`Self::cache_dir`] adds a cache.
    pub fn isolated() -> Self {
        Self {
            cache: None,
            system_fonts: false,
        }
    }

    /// The font cache in a directory, which need not exist yet, or none.
    pub fn cache_dir(mut self, dir: Option<impl Into<PathBuf>>) -> Self {
        self.cache = dir.map(FontCache::new);
        self
    }

    /// Whether the fonts installed on the machine are discovered.
    pub fn system_fonts(mut self, discover: bool) -> Self {
        self.system_fonts = discover;
        self
    }

    /// The font cache, if there is one.
    pub fn cache(&self) -> Option<&FontCache> {
        self.cache.as_ref()
    }

    /// Whether the fonts installed on the machine are discovered.
    pub fn discovers_system_fonts(&self) -> bool {
        self.system_fonts
    }

    /// The system fonts these settings allow: those [`system_fonts`] finds
    /// when discovery is on, else none, without looking.
    pub fn discover(&self) -> Vec<SystemFont> {
        if self.system_fonts {
            system_fonts()
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_settings_find_no_system_fonts() {
        let settings = FontSettings::isolated().cache_dir(Some("/tmp/folio-fonts"));
        assert!(!settings.discovers_system_fonts());
        assert!(settings.discover().is_empty());
        assert_eq!(
            settings.cache().map(FontCache::dir),
            Some(std::path::Path::new("/tmp/folio-fonts"))
        );
        assert!(FontSettings::isolated().cache().is_none());
    }

    #[test]
    fn the_default_discovers_system_fonts() {
        assert!(FontSettings::default().discovers_system_fonts());
    }
}
