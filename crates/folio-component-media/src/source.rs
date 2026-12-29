//! Where an online video is: the site and the video's name on it, read
//! from the address a person copies from the site.

use ecow::{EcoString, eco_format};

/// A site whose videos play on a live slide.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Site {
    /// YouTube.
    YouTube,
    /// Vimeo.
    Vimeo,
}

impl Site {
    /// Its name in an embed: `youtube` or `vimeo`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::YouTube => "youtube",
            Self::Vimeo => "vimeo",
        }
    }
}

/// A video on a site.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Source {
    /// The site.
    pub site: Site,
    /// The video's name on it: letters, digits, `_` and `-` only.
    pub id: EcoString,
    /// The key of an unlisted Vimeo video, which its address carries.
    pub key: Option<EcoString>,
    /// Where the address starts the video, in whole seconds.
    pub from: Option<u32>,
}

impl Source {
    /// The video that an address names; `None` for an address that is not
    /// one of a video on a site named here.
    pub fn parse(address: &str) -> Option<Self> {
        let address = address.trim();
        let rest = address
            .strip_prefix("https://")
            .or_else(|| address.strip_prefix("http://"))
            .unwrap_or(address);
        let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
        let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
        let (host, path) = rest.split_once('/')?;
        let host = host.to_ascii_lowercase();
        let host = host.strip_prefix("www.").unwrap_or(&host);
        let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        let parameter = |name: &str| {
            query
                .split('&')
                .chain(fragment.split('&'))
                .filter_map(|pair| pair.split_once('='))
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value)
        };
        let from = parameter("t")
            .or_else(|| parameter("start"))
            .and_then(seconds);
        match host {
            "youtube.com"
            | "m.youtube.com"
            | "music.youtube.com"
            | "youtube-nocookie.com"
            | "youtu.be" => {
                let id = match parts.as_slice() {
                    [id] if host == "youtu.be" => id,
                    ["watch"] => parameter("v")?,
                    ["embed" | "shorts" | "live" | "v", id] => id,
                    _ => return None,
                };
                (id.len() == 11 && is_word(id)).then(|| Self {
                    site: Site::YouTube,
                    id: id.into(),
                    key: None,
                    from,
                })
            }
            "vimeo.com" | "player.vimeo.com" => {
                let (id, key) = match parts.as_slice() {
                    // With the key of an unlisted one after it.
                    [id] | ["video", id] => (id, None),
                    [id, key] if is_number(id) => (id, Some(*key)),
                    ["video", id, key] => (id, Some(*key)),
                    ["channels", _, id]
                    | ["groups", _, "videos", id]
                    | ["showcase" | "album", _, "video", id] => (id, None),
                    _ => return None,
                };
                let key = key.or_else(|| parameter("h"));
                if !is_number(id) || key.is_some_and(|key| !is_word(key)) {
                    return None;
                }
                Some(Self {
                    site: Site::Vimeo,
                    id: (*id).into(),
                    key: key.map(EcoString::from),
                    from,
                })
            }
            _ => None,
        }
    }

    /// The address of the video's page, which starts it at `from` seconds.
    pub fn page(&self, from: u32) -> EcoString {
        let (id, key) = (&self.id, self.key.as_deref());
        match self.site {
            Site::YouTube if from > 0 => {
                eco_format!("https://www.youtube.com/watch?v={id}&t={from}s")
            }
            Site::YouTube => eco_format!("https://www.youtube.com/watch?v={id}"),
            Site::Vimeo => {
                let mut page = eco_format!("https://vimeo.com/{id}");
                if let Some(key) = key {
                    page.push('/');
                    page.push_str(key);
                }
                if from > 0 {
                    page.push_str(&eco_format!("#t={from}s"));
                }
                page
            }
        }
    }
}

/// Whether a part of an address is a name or a key.
fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// The time an address writes, in whole seconds: `90`, `90s`, `1m30s` or
/// `1h2m3s`.
fn seconds(text: &str) -> Option<u32> {
    let mut total = 0u32;
    let mut number = None::<u32>;
    for c in text.chars() {
        if let Some(digit) = c.to_digit(10) {
            number = Some(number.unwrap_or(0).checked_mul(10)?.checked_add(digit)?);
            continue;
        }
        let unit = match c {
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        total = total.checked_add(number.take()?.checked_mul(unit)?)?;
    }
    total.checked_add(number.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(address: &str) -> Option<(&'static str, String, Option<String>, Option<u32>)> {
        let source = Source::parse(address)?;
        Some((
            source.site.as_str(),
            source.id.to_string(),
            source.key.map(|key| key.to_string()),
            source.from,
        ))
    }

    #[test]
    fn addresses_of_videos() {
        let youtube = |from| Some(("youtube", "aqz-KE-bpKQ".to_owned(), None, from));
        for address in [
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            "http://youtube.com/watch?list=PL12&v=aqz-KE-bpKQ&index=3",
            "https://m.youtube.com/watch?v=aqz-KE-bpKQ",
            "https://youtu.be/aqz-KE-bpKQ?si=x1",
            "youtu.be/aqz-KE-bpKQ",
            "https://www.youtube.com/shorts/aqz-KE-bpKQ",
            "https://www.youtube.com/live/aqz-KE-bpKQ/",
            "https://www.youtube-nocookie.com/embed/aqz-KE-bpKQ",
        ] {
            assert_eq!(read(address), youtube(None), "{address}");
        }
        assert_eq!(read("https://youtu.be/aqz-KE-bpKQ?t=95"), youtube(Some(95)));
        assert_eq!(
            read("https://www.youtube.com/watch?v=aqz-KE-bpKQ&t=1h2m3s"),
            youtube(Some(3723))
        );
        let vimeo = |key: Option<&str>, from| {
            Some(("vimeo", "76979871".to_owned(), key.map(str::to_owned), from))
        };
        assert_eq!(read("https://vimeo.com/76979871"), vimeo(None, None));
        assert_eq!(
            read("https://vimeo.com/channels/staffpicks/76979871#t=1m5s"),
            vimeo(None, Some(65))
        );
        for address in [
            "https://vimeo.com/groups/114/videos/76979871",
            "https://vimeo.com/showcase/5551234/video/76979871",
        ] {
            assert_eq!(read(address), vimeo(None, None), "{address}");
        }
        assert_eq!(
            read("https://vimeo.com/76979871/ab12cd"),
            vimeo(Some("ab12cd"), None)
        );
        assert_eq!(
            read("https://player.vimeo.com/video/76979871?h=ab12cd"),
            vimeo(Some("ab12cd"), None)
        );
    }

    #[test]
    fn other_addresses() {
        for address in [
            "",
            "https://example.org/watch?v=aqz-KE-bpKQ",
            "https://www.youtube.com.example.org/watch?v=aqz-KE-bpKQ",
            "https://www.youtube.com/",
            "https://www.youtube.com/@channel",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/watch?v=aqz-KE-bp%22",
            "https://vimeo.com/about",
            "https://vimeo.com/event/76979871",
            "https://vimeo.com/groups/114",
            "https://vimeo.com/76979871/a\"b",
            "javascript:alert(1)//youtu.be/aqz-KE-bpKQ",
        ] {
            assert_eq!(read(address), None, "{address}");
        }
    }

    #[test]
    fn pages() {
        let page = |address: &str, from| Source::parse(address).unwrap().page(from).to_string();
        assert_eq!(
            page("youtu.be/aqz-KE-bpKQ", 0),
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ"
        );
        assert_eq!(
            page("youtu.be/aqz-KE-bpKQ", 65),
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ&t=65s"
        );
        assert_eq!(
            page("vimeo.com/76979871/ab12cd", 65),
            "https://vimeo.com/76979871/ab12cd#t=65s"
        );
    }
}
