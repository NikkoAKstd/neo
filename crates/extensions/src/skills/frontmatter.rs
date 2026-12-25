//! Découpe de l'en-tête `---` … `---` d'un `SKILL.md` et lecture YAML tolérante.

use serde::Deserialize;

use super::FRONTMATTER_MAX_BYTES;

/// Liste de chaînes écrite en liste YAML ou en chaîne seule (séparée par des virgules).
#[derive(Debug, Default)]
pub struct StringList(pub Vec<String>);

impl<'de> Deserialize<'de> for StringList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Many(Vec<String>),
            One(String),
            Other(serde::de::IgnoredAny),
        }
        Ok(StringList(
            match Raw::deserialize(d)? {
                Raw::Many(v) => v,
                Raw::One(s) => s.split(',').map(str::to_owned).collect(),
                Raw::Other(_) => Vec::new(),
            }
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
        ))
    }
}

/// Clés connues ; toute autre clé (`deps`, `metadata`, …) est ignorée.
#[derive(Debug, Default, Deserialize)]
pub struct Header {
    pub name: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub tags: StringList,
    #[serde(default)]
    pub related_skills: StringList,
    pub platforms: Option<StringList>,
}

/// Sépare l'en-tête du corps. Sans `---` initial : en-tête par défaut, texte entier en corps.
pub fn parse(text: &str) -> Result<(Header, &str), String> {
    split(text)
}

/// The same, for a header of another shape.
pub fn split<H: Default + serde::de::DeserializeOwned>(text: &str) -> Result<(H, &str), String> {
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return Ok((H::default(), text));
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            let header = &rest[..offset];
            if header.len() > FRONTMATTER_MAX_BYTES {
                return Err(format!(
                    "frontmatter larger than {FRONTMATTER_MAX_BYTES} bytes"
                ));
            }
            let body = &rest[offset + line.len()..];
            let parsed: Option<H> =
                serde_saphyr::from_str(header).map_err(|e| format!("invalid frontmatter: {e}"))?;
            return Ok((parsed.unwrap_or_default(), body));
        }
        offset += line.len();
        if offset > FRONTMATTER_MAX_BYTES {
            return Err(format!(
                "frontmatter larger than {FRONTMATTER_MAX_BYTES} bytes"
            ));
        }
    }
    Err("unterminated frontmatter".into())
}

/// Première ligne non vide qui n'est pas un titre.
pub fn first_body_line(body: &str) -> Option<String> {
    body.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
}
