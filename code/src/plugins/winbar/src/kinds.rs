//! What a symbol is, and how that looks.

/// Icon and highlight group of each LSP `SymbolKind` (1: File, …), the icons
/// as in the completion menu.
const KINDS: [(&str, &str); 26] = [
    ("\u{ea7b}", "Directory"),
    ("\u{f0169}", "Include"),
    ("\u{f0169}", "Include"),
    ("\u{f0169}", "Include"),
    ("\u{eb5b}", "Type"),
    ("\u{ea8c}", "Function"),
    ("\u{f05b7}", "Identifier"),
    ("\u{f0722}", "Identifier"),
    ("\u{f0493}", "Special"),
    ("\u{f15d}", "Type"),
    ("\u{f0e8}", "Type"),
    ("\u{192}", "Function"),
    ("\u{f01a6}", "Identifier"),
    ("\u{f03ff}", "Constant"),
    ("\u{eb8d}", "String"),
    ("\u{ea90}", "Number"),
    ("\u{ea8f}", "Boolean"),
    ("\u{ea8a}", "Type"),
    ("\u{ea8b}", "Type"),
    ("\u{ea93}", "Keyword"),
    ("\u{ea8f}", "Constant"),
    ("\u{f15d}", "Constant"),
    ("\u{f1b3}", "Structure"),
    ("\u{f0e7}", "Special"),
    ("\u{eb64}", "Operator"),
    ("\u{ea92}", "Type"),
];
const HEADING: (&str, &str) = ("#", "Title");

/// What a symbol is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// LSP's number.
    Lsp(u8),
    /// A heading in a text.
    Heading,
}

pub const MODULE: Kind = Kind::Lsp(2);
pub const CLASS: Kind = Kind::Lsp(5);
pub const METHOD: Kind = Kind::Lsp(6);
pub const ENUM: Kind = Kind::Lsp(10);
pub const INTERFACE: Kind = Kind::Lsp(11);
pub const FUNCTION: Kind = Kind::Lsp(12);
pub const CONSTANT: Kind = Kind::Lsp(14);
pub const STRUCT: Kind = Kind::Lsp(23);

impl Kind {
    /// Its icon, and that one's highlight group.
    pub fn look(self) -> (&'static str, &'static str) {
        match self {
            Kind::Lsp(n) => usize::from(n).checked_sub(1).and_then(|i| KINDS.get(i)).copied().unwrap_or(KINDS[12]),
            Kind::Heading => HEADING,
        }
    }

    /// Of a treesitter node that defines something, by its type
    /// (`function_item`, `class_declaration`); `None` for any other.
    pub fn of_node(node: &str) -> Option<Self> {
        let defines = ["_item", "_declaration", "_definition", "_specifier", "_statement", "_spec", "_signature"];
        let short = ["class", "module", "method", "singleton_method", "function"];
        if !defines.iter().any(|d| node.ends_with(d)) && !short.contains(&node) {
            return None;
        }
        let kinds = [
            ("method", METHOD),
            ("constructor", METHOD),
            ("function", FUNCTION),
            ("macro", FUNCTION),
            ("class", CLASS),
            ("impl", CLASS),
            ("struct", STRUCT),
            ("union", STRUCT),
            ("enum", ENUM),
            ("interface", INTERFACE),
            ("trait", INTERFACE),
            ("namespace", MODULE),
            ("module", MODULE),
            ("mod_", MODULE),
            ("const_", CONSTANT),
            ("type_", CLASS),
        ];
        kinds.into_iter().find(|(word, _)| node.contains(word)).map(|(_, kind)| kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nodes_that_define_something_have_a_kind() {
        for (node, kind) in [
            ("function_item", FUNCTION),
            ("method_definition", METHOD),
            ("class_declaration", CLASS),
            ("impl_item", CLASS),
            ("mod_item", MODULE),
            ("struct_specifier", STRUCT),
            ("class", CLASS),
        ] {
            assert_eq!(Kind::of_node(node), Some(kind), "{node}");
        }
        for node in ["function_call", "if_statement", "for_statement", "identifier", "parameters", "let_declaration"] {
            assert_eq!(Kind::of_node(node), None, "{node}");
        }
    }

    #[test]
    fn every_kind_has_a_look() {
        for n in 0..=30 {
            assert!(!Kind::Lsp(n).look().0.is_empty());
        }
    }
}
