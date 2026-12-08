//! Arbre YAML construit à partir des événements de `granit-parser`.

use std::collections::HashMap;

use serde_saphyr::granit_parser::{Event, Parser, ScalarStyle};

use super::YamlError;

/// Un scalaire tel que yaml.v3 le voit : texte après échappements, style, tag explicite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scalar {
    /// Texte du scalaire (`Node.Value` en Go).
    pub value: String,
    /// Vrai pour un scalaire entre guillemets ou en bloc (`indicatedString` en Go).
    pub quoted: bool,
    /// Tag explicite en forme courte (`!!str`, `!foo`), vide sans tag.
    pub tag: String,
}

/// Nœud YAML. Les alias sont développés (copie du nœud ancré), comme yaml.v3 le fait au décodage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// Scalaire.
    Scalar(Scalar),
    /// Séquence.
    Seq(Vec<Self>),
    /// Mapping, dans l'ordre du fichier.
    Map(Vec<(Self, Self)>),
}

impl Node {
    /// Scalaire simple non typé, pour les tests.
    #[must_use]
    pub fn plain(v: &str) -> Self {
        Self::Scalar(Scalar {
            value: v.to_owned(),
            quoted: false,
            tag: String::new(),
        })
    }

    /// Équivalent de `Node.ShortTag()` en Go.
    #[must_use]
    pub fn short_tag(&self) -> String {
        match self {
            Self::Scalar(s) => {
                if s.quoted {
                    return super::resolve::STR_TAG.to_owned();
                }
                if s.tag.is_empty() || s.tag == "!" {
                    return super::resolve::resolve("", &s.value)
                        .map(|(t, _)| t)
                        .unwrap_or_else(|_| super::resolve::STR_TAG.to_owned());
                }
                s.tag.clone()
            }
            Self::Seq(_) => "!!seq".to_owned(),
            Self::Map(_) => "!!map".to_owned(),
        }
    }

    /// Vrai si le nœud est un `null` (tag court `!!null`).
    #[must_use]
    pub fn is_null(&self) -> bool {
        self.short_tag() == super::resolve::NULL_TAG
    }
}

/// Forme courte d'un tag (`shortTag` de yaml.v3).
pub(crate) fn short_tag(tag: &str) -> String {
    const LONG: &str = "tag:yaml.org,2002:";
    tag.strip_prefix(LONG)
        .map_or_else(|| tag.to_owned(), |s| format!("!!{s}"))
}

enum Frame {
    Seq(Vec<Node>, usize),
    Map(Vec<(Node, Node)>, Option<Node>, usize),
}

/// Lit le premier document de `src`. `None` pour un flux sans document.
///
/// # Errors
/// [`YamlError::Syntax`] si le texte n'est pas du YAML valide.
pub fn parse_document(src: &str) -> Result<Option<Node>, YamlError> {
    let mut anchors: HashMap<usize, Node> = HashMap::new();
    let mut stack: Vec<Frame> = Vec::new();
    let mut root: Option<Node> = None;
    let mut in_doc = false;

    for ev in Parser::new_from_str(src) {
        let (ev, _span) = ev.map_err(|e| YamlError::Syntax(e.to_string()))?;
        let done = match ev {
            Event::DocumentStart { .. } => {
                in_doc = true;
                None
            }
            Event::DocumentEnd { .. } => {
                if in_doc {
                    break;
                }
                None
            }
            Event::StreamEnd { .. } => break,
            Event::Scalar {
                value,
                style,
                anchor_id,
                tag,
                ..
            } => {
                let quoted = !matches!(style, ScalarStyle::Plain { .. });
                let tag = tag.map_or_else(String::new, |t| {
                    short_tag(&format!("{}{}", t.handle(), t.suffix()))
                });
                let n = Node::Scalar(Scalar {
                    value: value.into_owned(),
                    quoted,
                    tag,
                });
                if anchor_id != 0 {
                    anchors.insert(anchor_id, n.clone());
                }
                Some(n)
            }
            Event::Alias { anchor_id, .. } => Some(
                anchors
                    .get(&anchor_id)
                    .cloned()
                    .ok_or_else(|| YamlError::Syntax(format!("unknown anchor {anchor_id}")))?,
            ),
            Event::SequenceStart { anchor_id, .. } => {
                stack.push(Frame::Seq(Vec::new(), anchor_id));
                None
            }
            Event::MappingStart { anchor_id, .. } => {
                stack.push(Frame::Map(Vec::new(), None, anchor_id));
                None
            }
            Event::SequenceEnd { .. } => match stack.pop() {
                Some(Frame::Seq(items, anchor)) => {
                    let n = Node::Seq(items);
                    if anchor != 0 {
                        anchors.insert(anchor, n.clone());
                    }
                    Some(n)
                }
                _ => return Err(YamlError::Syntax("unbalanced sequence".into())),
            },
            Event::MappingEnd { .. } => match stack.pop() {
                Some(Frame::Map(items, _, anchor)) => {
                    let n = Node::Map(items);
                    if anchor != 0 {
                        anchors.insert(anchor, n.clone());
                    }
                    Some(n)
                }
                _ => return Err(YamlError::Syntax("unbalanced mapping".into())),
            },
            _ => None,
        };
        let Some(n) = done else { continue };
        match stack.last_mut() {
            Some(Frame::Seq(items, _)) => items.push(n),
            Some(Frame::Map(items, key, _)) => match key.take() {
                Some(k) => items.push((k, n)),
                None => *key = Some(n),
            },
            None => root = Some(n),
        }
    }

    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_and_quotes() {
        let n = parse_document("a: &x 'b'\nc: *x\nd:\n").ok().flatten();
        let Some(Node::Map(items)) = n else {
            panic!("pas un mapping")
        };
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].1, items[1].1);
        assert!(items[2].1.is_null());
        assert!(!items[0].1.is_null());
    }

    #[test]
    fn empty_stream() {
        assert_eq!(parse_document("# rien\n"), Ok(None));
    }
}
