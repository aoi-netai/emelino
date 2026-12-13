//! Syntax reader for tools/check_ir_coverage.py. Keep this outside the product workspace.
use quote::ToTokens;
use syn::{Fields, Item, Visibility};

fn row(index: usize, id: impl std::fmt::Display, kind: &str, value: &str) {
    println!("{index}\t{id}\t{kind}\t{value}");
}

fn tokens(item: &impl ToTokens) -> String {
    item.to_token_stream()
        .to_string()
        .replace(['\t', '\n', '\r'], "")
}

fn fields(index: usize, name: &str, kind: &str, fields: &Fields) {
    let shape = match fields {
        Fields::Named(_) => "named",
        Fields::Unnamed(_) => "tuple",
        Fields::Unit => "unit",
    };
    row(index, name, kind, shape);
    for (position, field) in fields.iter().enumerate() {
        let key = match &field.ident {
            Some(ident) => ident.to_string(),
            None => position.to_string(),
        };
        row(index, format!("{name}.{key}"), "field", &tokens(&field.ty));
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for (index, path) in std::env::args_os().skip(1).enumerate() {
        let file = syn::parse_file(&std::fs::read_to_string(path)?)?;
        for item in file.items {
            match item {
                Item::Type(t) if matches!(t.vis, Visibility::Public(_)) => {
                    row(index, t.ident, "type_alias", &tokens(&t.ty));
                }
                Item::Struct(s) if matches!(s.vis, Visibility::Public(_)) => {
                    fields(index, &s.ident.to_string(), "struct", &s.fields);
                }
                Item::Enum(e) if matches!(e.vis, Visibility::Public(_)) => {
                    row(index, &e.ident, "enum", "");
                    for v in e.variants {
                        fields(
                            index,
                            &format!("{}::{}", e.ident, v.ident),
                            "variant",
                            &v.fields,
                        );
                    }
                }
                Item::Fn(f) => {
                    let test = f.attrs.iter().any(|attr| attr.path().is_ident("test"));
                    let kind = if test { "test" } else { "fn" };
                    row(index, f.sig.ident, kind, &tokens(&f.block));
                }
                _ => {}
            }
        }
    }
    Ok(())
}
