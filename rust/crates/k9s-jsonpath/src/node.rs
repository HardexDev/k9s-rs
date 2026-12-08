//! Les nœuds de l'arbre (`node.go`). `Display` reproduit les `String()` de Go.

use std::fmt;

/// Une borne d'un `[start:end:step]` (`ParamsEntry`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParamsEntry {
    pub value: i64,
    /// La valeur est écrite dans l'expression.
    pub known: bool,
    /// La fin vaut début + 1 parce que l'expression est un index seul (`[2]`).
    pub derived: bool,
}

impl fmt::Display for ParamsEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{{{} {} {}}}", self.value, self.known, self.derived)
    }
}

/// Un nœud du parser. Les listes (`ListNode`) sont des `Node::List`.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Text(String),
    /// `[start:end:step]`.
    Array([ParamsEntry; 3]),
    List(Vec<Node>),
    Field(String),
    /// `range`, `end` ou un nom inconnu, refusé à l'évaluation.
    Identifier(String),
    /// `[?(left op right)]` ; `left` et `right` sont des `Node::List`, l'opérateur `exists` n'a pas de droite.
    Filter {
        left: Box<Node>,
        right: Box<Node>,
        operator: String,
    },
    Int(i64),
    Float(f64),
    Wildcard,
    Recursive,
    /// `[a,b]` : une `Node::List` par élément.
    Union(Vec<Node>),
    Bool(bool),
}

impl fmt::Display for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Node::Text(t) => write!(f, "NodeText: {t}"),
            Node::Array([a, b, c]) => write!(f, "NodeArray: [{a} {b} {c}]"),
            Node::List(_) => f.write_str("NodeList"),
            Node::Field(v) => write!(f, "NodeField: {v}"),
            Node::Identifier(n) => write!(f, "NodeIdentifier: {n}"),
            Node::Filter {
                left,
                right,
                operator,
            } => write!(f, "NodeFilter: {left} {operator} {right}"),
            Node::Int(i) => write!(f, "NodeInt: {i}"),
            Node::Float(x) => write!(f, "NodeFloat: {x:.6}"),
            Node::Wildcard => f.write_str("NodeWildcard"),
            Node::Recursive => f.write_str("NodeRecursive"),
            Node::Union(_) => f.write_str("NodeUnion"),
            Node::Bool(b) => write!(f, "NodeBool: {b}"),
        }
    }
}
