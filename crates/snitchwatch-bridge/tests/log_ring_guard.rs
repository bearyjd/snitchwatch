//! The marker is a review boundary. Parse whole macro invocations and refuse
//! markers hidden inside token trees we cannot verify.
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use proc_macro2::{TokenStream, TokenTree};
use snitchwatch_bridge::log_ring::FIELDS;
use syn::{
    parse::{ParseStream, Parser},
    punctuated::Punctuated,
    visit::Visit,
    Expr, Lit, Macro, Token,
};

fn marker_count(tokens: TokenStream) -> usize {
    tokens
        .into_iter()
        .map(|token| match token {
            TokenTree::Group(group) => marker_count(group.stream()),
            TokenTree::Ident(name) => usize::from(name == "ring"),
            TokenTree::Literal(literal) => usize::from(
                syn::parse_str::<syn::LitStr>(&literal.to_string())
                    .is_ok_and(|s| s.value() == "ring"),
            ),
            TokenTree::Punct(_) => 0,
        })
        .sum()
}

fn macro_args(input: ParseStream<'_>) -> syn::Result<Punctuated<Expr, Token![,]>> {
    // Explicit metadata target is allowed only as a static string.
    if input.peek(syn::Ident) && input.peek2(Token![:]) && !input.peek2(Token![::]) {
        let name: syn::Ident = input.parse()?;
        if name != "target" {
            return Err(syn::Error::new(
                name.span(),
                "unsupported ring event metadata",
            ));
        }
        input.parse::<Token![:]>()?;
        input.parse::<syn::LitStr>()?;
        input.parse::<Token![,]>()?;
    }
    Punctuated::parse_terminated(input)
}

fn simple_name(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Path(path) if path.qself.is_none() => path.path.get_ident().map(ToString::to_string),
        _ => None,
    }
}

fn literal_message(expr: &Expr) -> bool {
    matches!(expr, Expr::Lit(lit) if matches!(&lit.lit, Lit::Str(text) if !text.value().contains('{')))
}

fn check(mac: &Macro) -> Result<(), &'static str> {
    let count = marker_count(mac.tokens.clone());
    if count == 0 {
        return Ok(());
    }
    let name = mac.path.segments.last().unwrap().ident.to_string();
    let path: Vec<_> = mac
        .path
        .segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect();
    if count != 1
        || !(path.len() == 1 || (path.len() == 2 && path[0] == "tracing"))
        || !matches!(
            name.as_str(),
            "event" | "error" | "warn" | "info" | "debug" | "trace"
        )
    {
        return Err("ring marker outside a supported tracing invocation");
    }
    let args = macro_args
        .parse2(mac.tokens.clone())
        .map_err(|_| "invalid marked tracing syntax or field sigil")?;
    let mut args = args.iter();
    if name == "event" && !matches!(args.next(), Some(Expr::Path(_))) {
        return Err("marked event must use a tracing level path");
    }
    let mut args = args.peekable();
    let mut marker = false;
    let mut message = false;
    let mut seen = BTreeSet::new();
    while let Some(arg) = args.next() {
        let (field, value) = match arg {
            Expr::Assign(assign) => (simple_name(&assign.left), Some(assign.right.as_ref())),
            Expr::Path(_) => (simple_name(arg), None),
            _ if args.peek().is_none() && literal_message(arg) && !message => {
                message = true;
                continue;
            }
            _ => return Err("expected a field or a single literal message"),
        };
        let field = field.ok_or("expected a plain field name")?;
        if !seen.insert(field.clone()) {
            return Err("duplicate ring field");
        }
        match (field.as_str(), value) {
            ("ring", Some(Expr::Lit(lit))) if matches!(&lit.lit, Lit::Bool(value) if value.value) => {
                marker = true
            }
            ("message", Some(value))
                if !message && args.peek().is_none() && literal_message(value) =>
            {
                message = true
            }
            ("kind" | "error_kind", Some(Expr::Lit(lit))) if matches!(lit.lit, Lit::Str(_)) => {}
            ("kind" | "error_kind", Some(Expr::MethodCall(call)))
                if call.method == "ring_str"
                    && call.args.is_empty()
                    && call.turbofish.is_none() => {}
            ("kind" | "error_kind", _) => {
                return Err("ring text field must use a string literal or ring_str()")
            }
            _ if FIELDS.contains(&field.as_str()) => {}
            _ => return Err("unexpected ring field or marker"),
        }
    }
    if marker && message {
        Ok(())
    } else {
        Err("marked tracing event needs ring = true and a literal message")
    }
}

fn test_only(module: &syn::ItemMod) -> bool {
    module.attrs.iter().any(|attribute| {
        attribute.path().is_ident("cfg")
            && attribute
                .parse_args::<syn::Ident>()
                .is_ok_and(|cfg| cfg == "test")
    })
}

#[derive(Default)]
struct Guard {
    errors: Vec<String>,
    marked: usize,
}

impl<'ast> Visit<'ast> for Guard {
    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        if !test_only(module) {
            syn::visit::visit_item_mod(self, module);
        }
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        if marker_count(mac.tokens.clone()) != 0 {
            self.marked += 1;
            if let Err(error) = check(mac) {
                self.errors.push(format!(
                    "{error}: {}!({})",
                    mac.path.segments.last().unwrap().ident,
                    mac.tokens
                ));
            }
        }
    }

    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        if let syn::Meta::List(list) = &attribute.meta {
            if marker_count(list.tokens.clone()) != 0 {
                self.errors
                    .push(format!("ring marker hidden in attribute: {}", list.tokens));
            }
        }
    }
}

fn inspect(source: &str) -> Guard {
    let syntax = syn::parse_file(source).unwrap();
    let mut guard = Guard::default();
    guard.visit_file(&syntax);
    guard
}

fn sources(path: &Path, out: &mut Vec<(PathBuf, syn::File)>) {
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            sources(&entry.unwrap().path(), out);
        }
    } else if path.extension().is_some_and(|ext| ext == "rs") {
        let source = fs::read_to_string(path).unwrap();
        out.push((path.to_owned(), syn::parse_file(&source).unwrap()));
    }
}

fn test_module_path(file: &Path, module: &syn::ItemMod) -> Option<PathBuf> {
    if !test_only(module) || module.content.is_some() {
        return None;
    }
    let parent = file.parent()?;
    for attribute in &module.attrs {
        if attribute.path().is_ident("path") {
            let syn::Meta::NameValue(path) = &attribute.meta else {
                return None;
            };
            let Expr::Lit(lit) = &path.value else {
                return None;
            };
            let Lit::Str(path) = &lit.lit else {
                return None;
            };
            return Some(parent.join(path.value()));
        }
    }
    let stem = file.file_stem()?.to_str()?;
    let directory = if matches!(stem, "lib" | "main" | "mod") {
        parent.to_owned()
    } else {
        parent.join(stem)
    };
    let flat = directory.join(format!("{}.rs", module.ident));
    if flat.is_file() {
        Some(flat)
    } else {
        Some(directory.join(module.ident.to_string()).join("mod.rs"))
    }
}

#[test]
fn bridge_ring_calls_use_reviewed_syntax() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    sources(&here.join("src"), &mut files);
    sources(&here.join("../snitchwatch-bridge-cli/src"), &mut files);

    // Exclude only modules declared test-only in the source tree. Their
    // macros can use other types of ring intentionally.
    let test_files: BTreeSet<_> = files
        .iter()
        .flat_map(|(path, syntax)| {
            syntax.items.iter().filter_map(move |item| match item {
                syn::Item::Mod(module) => test_module_path(path, module),
                _ => None,
            })
        })
        .collect();
    let mut marked = 0;
    for (path, syntax) in &files {
        if !test_files.contains(path) {
            let mut guard = Guard::default();
            guard.visit_file(syntax);
            assert!(
                guard.errors.is_empty(),
                "{}: {:#?}",
                path.display(),
                guard.errors
            );
            marked += guard.marked;
        }
    }
    assert!(marked >= 6, "the reviewed callsites were not found");
}

#[test]
fn guard_rejects_unsafe_and_unattributed_markers() {
    for bad in [
        r#"warn!(ring = true, path = path, "safe");"#,
        r#"warn!(ring = true, notif = ?reply, "safe");"#,
        r#"warn!(ring = true, %corr, "safe");"#,
        r#"warn!(ring = true, "path: {path}");"#,
        r#"warn!(ring = true, "path: {}", path);"#,
        r#"warn!(ring = true, message = msg);"#,
        r#"warn!(ring = true, kind = data.as_str(), "safe");"#,
        r#"warn!(ring = true, error_kind = err, "safe");"#,
        r#"warn!({ring = true, path = data}, "secret");"#,
        r#"warn!("ring" = true, "secret {value}");"#,
        r#"warn!(ring = true, message = "safe", "duplicate");"#,
        r#"macro_rules! hidden { () => { warn!(ring = true, "x"); } }"#,
        r#"wrapper!(warn!(ring = true, "x"));"#,
    ] {
        let guard = inspect(&format!("fn fixture() {{ {bad} }}"));
        assert!(!guard.errors.is_empty(), "accepted {bad}");
    }
    let good = inspect(
        r#"fn fixture() { tracing::warn!(
        ring = true, notif = reply.id, ok, kind = action.ring_str(), "ignoring a late reply"
    ); }"#,
    );
    assert_eq!(good.marked, 1);
    assert!(good.errors.is_empty(), "{:?}", good.errors);
}
