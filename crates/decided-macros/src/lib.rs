//! Proc macros for Decided values.
//!
//! The macros validate that the referenced wiki note exists at compile time and
//! expand to ordinary [`decided::Decided`] or [`decided::Open`] values. Call
//! sites stay in normal Rust syntax so the CLI source scanner can recover IDs,
//! arguments, file names, and line numbers without generated metadata.

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::{parse_macro_input, Expr, ExprClosure, Ident, LitStr, Pat, Token};

mod wiki;

fn compile_error(span: Span, message: impl AsRef<str>) -> TokenStream {
    syn::Error::new(span, message.as_ref())
        .to_compile_error()
        .into()
}

fn check_note(macro_name: &str, id: &LitStr) -> Result<(), TokenStream> {
    wiki::ensure_note_exists(&id.value())
        .map(|_| ())
        .map_err(|error| {
            compile_error(
                id.span(),
                format!("{macro_name}! cannot resolve decision note: {error}"),
            )
        })
}

struct DecidedInput {
    id: LitStr,
    value: Expr,
}

impl Parse for DecidedInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let id: LitStr = input.parse()?;
        input.parse::<Token![,]>()?;
        let value: Expr = input.parse()?;
        if input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
        }
        if !input.is_empty() {
            return Err(input.error("unexpected tokens after decided! arguments"));
        }
        Ok(Self { id, value })
    }
}

struct OpenInput {
    id: LitStr,
    value: Expr,
}

impl Parse for OpenInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let id: LitStr = input.parse()?;
        input.parse::<Token![,]>()?;

        // Accept `open!("id", assume: value)` and also a bare value form.
        let fork = input.fork();
        if fork.peek(Ident) {
            if let Ok(label) = fork.parse::<Ident>() {
                if fork.peek(Token![:]) {
                    if label == "assume" {
                        let _: Ident = input.parse()?;
                        input.parse::<Token![:]>()?;
                    } else {
                        return Err(syn::Error::new(
                            label.span(),
                            format!("open! expected `assume: <value>`, found `{label}:`"),
                        ));
                    }
                }
            }
        }

        let value: Expr = input.parse()?;
        if input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
        }
        if !input.is_empty() {
            return Err(input.error("unexpected tokens after open! arguments"));
        }
        Ok(Self { id, value })
    }
}

struct DeriveInput {
    id: LitStr,
    closure: ExprClosure,
}

impl Parse for DeriveInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let id: LitStr = input.parse()?;
        input.parse::<Token![,]>()?;
        let expr: Expr = input.parse()?;
        if input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
        }
        if !input.is_empty() {
            return Err(input.error("unexpected tokens after derive! arguments"));
        }
        match expr {
            Expr::Closure(closure) => Ok(Self { id, closure }),
            other => Err(syn::Error::new_spanned(
                other,
                "derive! expects a closure like |upstream_a, upstream_b| expression",
            )),
        }
    }
}

fn closure_param_idents(closure: &ExprClosure) -> syn::Result<Vec<Ident>> {
    let mut idents = Vec::new();
    for pattern in &closure.inputs {
        match pattern {
            Pat::Ident(pat_ident) if pat_ident.subpat.is_none() => {
                idents.push(pat_ident.ident.clone());
            }
            other => {
                return Err(syn::Error::new_spanned(
                    other,
                    "derive! closure parameters must be simple identifiers naming upstream Decided/Open bindings",
                ));
            }
        }
    }
    Ok(idents)
}

/// Construct a [`decided::Decided`] value after checking `wiki/<id>.md` exists.
///
/// ```ignore
/// let cutoff = decided!("imu_cutoff", Hertz(40.0));
/// ```
#[proc_macro]
pub fn decided(input: TokenStream) -> TokenStream {
    let parsed = parse_macro_input!(input as DecidedInput);
    if let Err(error) = check_note("decided", &parsed.id) {
        return error;
    }
    let value = parsed.value;
    quote! { ::decided::Decided::new(#value) }.into()
}

/// Construct an [`decided::Open`] value after checking `wiki/<id>.md` exists.
///
/// ```ignore
/// let time = open!("contact_time", assume: Minutes(30.0));
/// ```
#[proc_macro]
pub fn open(input: TokenStream) -> TokenStream {
    let parsed = parse_macro_input!(input as OpenInput);
    if let Err(error) = check_note("open", &parsed.id) {
        return error;
    }
    let value = parsed.value;
    quote! { ::decided::Open::new(#value) }.into()
}

/// Compute a derived [`decided::Decided`] value after checking `wiki/<id>.md`.
///
/// Closure parameters name upstream `Decided`/`Open` bindings in the enclosing
/// scope; the macro passes each binding's `.value` into the closure and wraps
/// the result in [`decided::Decided`].
///
/// ```ignore
/// let tank = derive!("tank_volume", |flow, time, baffle|
///     contact_volume(flow, time, baffle));
/// ```
#[proc_macro]
pub fn derive(input: TokenStream) -> TokenStream {
    let parsed = parse_macro_input!(input as DeriveInput);
    if let Err(error) = check_note("derive", &parsed.id) {
        return error;
    }

    let params = match closure_param_idents(&parsed.closure) {
        Ok(params) => params,
        Err(error) => return error.to_compile_error().into(),
    };
    let closure = parsed.closure;
    let values: Vec<TokenStream2> = params.iter().map(|param| quote! { #param.value }).collect();
    let call = if values.is_empty() {
        quote! { (#closure)() }
    } else {
        quote! { (#closure)(#(#values),*) }
    };
    quote! { ::decided::Decided::new(#call) }.into()
}
