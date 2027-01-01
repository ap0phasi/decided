//! `syn`-based Rust source scanning for `decided!`, `open!`, and `derive!`.
//!
//! The scanner is recomputed from source on every CLI run, so graph and
//! manifest data can never be stale. It captures macro arguments, file, line,
//! column, statically readable values/units, and data-flow edges from `derive!`
//! closure parameters back to the upstream decided/open/derived bindings in the
//! enclosing lexical scope.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use proc_macro2::{Span, TokenStream, TokenTree};
use quote::ToTokens;
use serde_json::{Number, Value};
use syn::parse::{Parse, ParseStream};
use syn::visit::Visit;
use syn::{
    Block, Expr, ExprClosure, ExprMacro, Ident, ImplItem, ItemImpl, Lit, LitStr, Local, Macro, Pat,
    Token, Type,
};

use crate::graph::{CallSite, DataFlowEdge, MacroKind};

/// A single scanned macro call with its captured arguments and manifest data.
#[derive(Clone, Debug, PartialEq)]
pub struct ScannedSite {
    /// Note ID passed as the first macro argument.
    pub note_id: String,
    /// Macro family used at the site.
    pub kind: MacroKind,
    /// Source file path relative to the scan root when scanning a directory.
    pub file: PathBuf,
    /// 1-based source line.
    pub line: usize,
    /// 1-based source column.
    pub column: usize,
    /// Token-rendered top-level macro arguments after the macro name.
    pub arguments: Vec<String>,
    /// Value expression text (`decided!`/`open!`) or closure body text (`derive!`).
    pub expression: String,
    /// Statically captured JSON value; `derive!` records the computation expression.
    pub value: Value,
    /// Unit constructor name when the value was written as `Unit(inner)`.
    pub unit: Option<String>,
    /// Upstream note IDs resolved from `derive!` closure parameters.
    pub upstream_ids: Vec<String>,
}

/// One scanned `impl Admissible for <Unit>` range declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct AdmissibleRange {
    /// Unit type name from the impl target.
    pub unit: String,
    /// Inclusive lower bound from `const MIN`.
    pub min: f64,
    /// Inclusive upper bound from `const MAX`.
    pub max: f64,
    /// Source file path relative to the scan root when scanning a directory.
    pub file: PathBuf,
    /// 1-based source line of the `impl` block.
    pub line: usize,
}

/// Result of scanning one or more Rust source roots.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceScan {
    /// All captured macro sites in deterministic source order.
    pub sites: Vec<ScannedSite>,
    /// Graph call-site records derived from [`SourceScan::sites`].
    pub call_sites: Vec<CallSite>,
    /// Data-flow edges derived from `derive!` closure parameters.
    pub data_flow_edges: Vec<DataFlowEdge>,
    /// Admissible unit ranges declared in scanned Rust sources.
    pub admissible: Vec<AdmissibleRange>,
}

impl SourceScan {
    /// Note IDs referenced by `open!` sites.
    #[must_use]
    pub fn open_note_ids(&self) -> BTreeSet<String> {
        self.sites
            .iter()
            .filter(|site| site.kind == MacroKind::Open)
            .map(|site| site.note_id.clone())
            .collect()
    }

    /// Note IDs referenced by `decided!` sites.
    #[must_use]
    pub fn decided_note_ids(&self) -> BTreeSet<String> {
        self.sites
            .iter()
            .filter(|site| site.kind == MacroKind::Decided)
            .map(|site| site.note_id.clone())
            .collect()
    }

    /// Note IDs referenced by `derive!` sites.
    #[must_use]
    pub fn derived_note_ids(&self) -> BTreeSet<String> {
        self.sites
            .iter()
            .filter(|site| site.kind == MacroKind::Derive)
            .map(|site| site.note_id.clone())
            .collect()
    }
}

/// Errors produced while discovering, parsing, or scanning Rust sources.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanError {
    /// Filesystem error reading a directory or source file.
    Io {
        /// Path involved.
        path: PathBuf,
        /// Human-readable I/O message.
        message: String,
    },
    /// `syn` could not parse a Rust source file.
    Parse {
        /// Source file path.
        file: PathBuf,
        /// Optional 1-based line.
        line: usize,
        /// Parser diagnostic.
        message: String,
    },
    /// A recognized macro call used syntax the scanner cannot capture.
    UnsupportedMacroSyntax {
        /// Source file path.
        file: PathBuf,
        /// 1-based line.
        line: usize,
        /// Macro name.
        macro_name: String,
        /// Diagnostic.
        message: String,
    },
    /// Two `impl Admissible for <Unit>` blocks declare the same unit.
    DuplicateAdmissibleImplementation {
        /// Duplicated unit name.
        unit: String,
        /// File of the first declaration.
        first_file: PathBuf,
        /// 1-based line of the first declaration.
        first_line: usize,
        /// File of the second declaration.
        second_file: PathBuf,
        /// 1-based line of the second declaration.
        second_line: usize,
    },
    /// An `impl Admissible for <Unit>` block is malformed.
    InvalidAdmissibleImplementation {
        /// Source file path.
        file: PathBuf,
        /// 1-based line.
        line: usize,
        /// Unit name when it could be identified.
        unit: String,
        /// Diagnostic.
        message: String,
    },
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => {
                write!(f, "source scan I/O error for {}: {message}", path.display())
            }
            Self::Parse {
                file,
                line,
                message,
            } => {
                if *line > 0 {
                    write!(
                        f,
                        "failed to parse Rust source {}:{line}: {message}",
                        file.display()
                    )
                } else {
                    write!(
                        f,
                        "failed to parse Rust source {}: {message}",
                        file.display()
                    )
                }
            }
            Self::UnsupportedMacroSyntax {
                file,
                line,
                macro_name,
                message,
            } => write!(
                f,
                "unsupported {macro_name}! syntax at {}:{line}: {message}",
                file.display()
            ),
            Self::DuplicateAdmissibleImplementation {
                unit,
                first_file,
                first_line,
                second_file,
                second_line,
            } => write!(
                f,
                "duplicate Admissible implementation for unit `{unit}` at {}:{first_line} and {}:{second_line}",
                first_file.display(),
                second_file.display()
            ),
            Self::InvalidAdmissibleImplementation {
                file,
                line,
                unit,
                message,
            } => write!(
                f,
                "invalid Admissible implementation for unit `{unit}` at {}:{line}: {message}",
                file.display()
            ),
        }
    }
}

impl std::error::Error for ScanError {}

/// Recursively scan Rust `.rs` files under `root`.
///
/// Directory scanning skips VCS/build/generated directories (including
/// `target`, `worktrees`, hidden directories, `plans`, and test fixture crates
/// under `tests/fixtures`). Returned file paths are relative to `root`.
pub fn scan_sources(root: impl AsRef<Path>) -> Result<SourceScan, ScanError> {
    scan_roots([root.as_ref().to_path_buf()])
}

/// Recursively scan Rust `.rs` files under a list of roots.
pub fn scan_roots<I, P>(roots: I) -> Result<SourceScan, ScanError>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    scan_roots_with_wiki(roots, None)
}

/// Recursively scan Rust `.rs` files under a list of roots, keeping the nested
/// example that owns `wiki_dir` visible to the scan.
///
/// Nested example directories containing their own `wiki/` are skipped unless
/// explicitly listed in `roots` or `wiki_dir` points inside that wiki; pass
/// `None` for ordinary root scans.
pub fn scan_roots_with_wiki<I, P>(
    roots: I,
    wiki_dir: Option<&Path>,
) -> Result<SourceScan, ScanError>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    let roots: Vec<PathBuf> = roots
        .into_iter()
        .map(|root| root.as_ref().to_path_buf())
        .collect();
    let explicit_roots: BTreeSet<PathBuf> = roots
        .iter()
        .map(|root| root.canonicalize().unwrap_or_else(|_| root.clone()))
        .collect();
    let active_wiki =
        wiki_dir.map(|wiki| wiki.canonicalize().unwrap_or_else(|_| wiki.to_path_buf()));
    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
    for root in &roots {
        let metadata = fs::metadata(root).map_err(|err| ScanError::Io {
            path: root.clone(),
            message: err.to_string(),
        })?;
        if metadata.is_file() {
            if root.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                let display = root
                    .file_name()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| root.clone());
                files.push((root.clone(), display));
            }
        } else if metadata.is_dir() {
            collect_rust_files(
                root,
                root,
                &explicit_roots,
                active_wiki.as_deref(),
                &mut files,
            )?;
        }
    }
    files.sort_by(|left, right| left.1.cmp(&right.1));

    let mut scan = SourceScan::default();
    let mut seen_files: BTreeSet<PathBuf> = BTreeSet::new();
    for (path, display) in files {
        if !seen_files.insert(display.clone()) {
            continue;
        }
        let mut file_scan = scan_file(&path, &display)?;
        scan.sites.append(&mut file_scan.sites);
        scan.data_flow_edges.append(&mut file_scan.data_flow_edges);
        scan.admissible.append(&mut file_scan.admissible);
    }

    scan.sites.sort_by(|left, right| {
        (&left.file, left.line, left.column).cmp(&(&right.file, right.line, right.column))
    });
    scan.call_sites = scan
        .sites
        .iter()
        .map(|site| {
            CallSite::new(
                site.note_id.clone(),
                site.kind,
                site.file.clone(),
                site.line,
            )
        })
        .collect();
    scan.data_flow_edges.sort();
    scan.data_flow_edges.dedup();
    scan.admissible.sort_by(|left, right| {
        (&left.file, left.line, &left.unit).cmp(&(&right.file, right.line, &right.unit))
    });
    let mut seen_admissible: BTreeMap<String, (PathBuf, usize)> = BTreeMap::new();
    for range in &scan.admissible {
        if let Some((first_file, first_line)) = seen_admissible.get(&range.unit) {
            return Err(ScanError::DuplicateAdmissibleImplementation {
                unit: range.unit.clone(),
                first_file: first_file.clone(),
                first_line: *first_line,
                second_file: range.file.clone(),
                second_line: range.line,
            });
        }
        seen_admissible.insert(range.unit.clone(), (range.file.clone(), range.line));
    }
    Ok(scan)
}

fn collect_rust_files(
    root: &Path,
    dir: &Path,
    explicit_roots: &BTreeSet<PathBuf>,
    active_wiki: Option<&Path>,
    files: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), ScanError> {
    let mut entries: Vec<fs::DirEntry> = fs::read_dir(dir)
        .map_err(|err| ScanError::Io {
            path: dir.to_path_buf(),
            message: err.to_string(),
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| ScanError::Io {
            path: dir.to_path_buf(),
            message: err.to_string(),
        })?;
    entries.sort_by_key(fs::DirEntry::path);

    for entry in entries {
        let file_type = entry.file_type().map_err(|err| ScanError::Io {
            path: entry.path(),
            message: err.to_string(),
        })?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        let relative = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        if file_type.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if should_skip_dir(&name, &relative) {
                continue;
            }
            let nested_wiki = path.join("wiki");
            if nested_wiki.is_dir() {
                let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
                let candidate_wiki = nested_wiki
                    .canonicalize()
                    .unwrap_or_else(|_| nested_wiki.clone());
                let is_active = active_wiki.is_some_and(|wiki| candidate_wiki == wiki);
                if !explicit_roots.contains(&canonical) && !is_active {
                    continue;
                }
            }
            collect_rust_files(root, &path, explicit_roots, active_wiki, files)?;
        } else if file_type.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("rs")
        {
            files.push((path, relative));
        }
    }
    Ok(())
}

fn should_skip_dir(name: &str, relative: &Path) -> bool {
    if name.starts_with('.') {
        return true;
    }
    if matches!(
        name,
        "target" | "worktrees" | "node_modules" | "plans" | "vendor" | "dist"
    ) {
        return true;
    }
    let components: Vec<String> = relative
        .components()
        .filter_map(|component| component.as_os_str().to_str().map(str::to_owned))
        .collect();
    components
        .windows(2)
        .any(|pair| pair[0] == "tests" && pair[1] == "fixtures")
}

struct FileScan {
    sites: Vec<ScannedSite>,
    data_flow_edges: Vec<DataFlowEdge>,
    admissible: Vec<AdmissibleRange>,
}

fn scan_file(path: &Path, display: &Path) -> Result<FileScan, ScanError> {
    let source = fs::read_to_string(path).map_err(|err| ScanError::Io {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;
    let ast = syn::parse_file(&source).map_err(|err| ScanError::Parse {
        file: display.to_path_buf(),
        line: span_line(err.span()),
        message: err.to_string(),
    })?;
    let mut visitor = ScanVisitor::new(display.to_path_buf());
    visitor.visit_file(&ast);
    if let Some(error) = visitor.error {
        return Err(error);
    }
    visitor.scopes.clear();
    Ok(FileScan {
        sites: visitor.sites,
        data_flow_edges: visitor.data_flow_edges,
        admissible: visitor.admissible,
    })
}

struct ScanVisitor {
    file: PathBuf,
    sites: Vec<ScannedSite>,
    data_flow_edges: Vec<DataFlowEdge>,
    admissible: Vec<AdmissibleRange>,
    scopes: Vec<BTreeMap<String, String>>,
    error: Option<ScanError>,
}

impl ScanVisitor {
    fn new(file: PathBuf) -> Self {
        Self {
            file,
            sites: Vec::new(),
            data_flow_edges: Vec::new(),
            admissible: Vec::new(),
            scopes: vec![BTreeMap::new()],
            error: None,
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
    }

    fn pop_scope(&mut self) {
        if self.scopes.len() > 1 {
            self.scopes.pop();
        }
    }

    fn bind(&mut self, name: &str, note_id: &str) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), note_id.to_string());
        }
    }

    fn resolve_binding(&self, name: &str) -> Option<String> {
        for scope in self.scopes.iter().rev() {
            if let Some(note_id) = scope.get(name) {
                return Some(note_id.clone());
            }
        }
        None
    }
}

impl<'ast> Visit<'ast> for ScanVisitor {
    fn visit_item_impl(&mut self, item: &'ast ItemImpl) {
        if self.error.is_none() {
            match collect_admissible_range(item, &self.file) {
                Ok(Some(range)) => self.admissible.push(range),
                Ok(None) => {}
                Err(error) => self.error = Some(error),
            }
        }
        syn::visit::visit_item_impl(self, item);
    }

    fn visit_block(&mut self, block: &'ast Block) {
        self.push_scope();
        for statement in &block.stmts {
            self.visit_stmt(statement);
        }
        self.pop_scope();
    }

    fn visit_local(&mut self, local: &'ast Local) {
        if let Some(init) = &local.init {
            self.visit_expr(&init.expr);
            if let Some((note_id, _kind)) = direct_macro_target(&init.expr) {
                match &local.pat {
                    Pat::Ident(pat_ident) if pat_ident.subpat.is_none() => {
                        self.bind(&pat_ident.ident.to_string(), &note_id);
                    }
                    Pat::Type(pat_type) => {
                        if let Pat::Ident(pat_ident) = pat_type.pat.as_ref() {
                            if pat_ident.subpat.is_none() {
                                self.bind(&pat_ident.ident.to_string(), &note_id);
                            }
                        }
                    }
                    _ => {}
                }
            }
            if let Some((_, diverge)) = &init.diverge {
                self.visit_expr(diverge);
            }
        }
    }

    fn visit_expr_macro(&mut self, expr: &'ast ExprMacro) {
        self.visit_macro(&expr.mac);
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        if self.error.is_some() {
            return;
        }
        let Some(kind) = mac
            .path
            .segments
            .last()
            .and_then(|segment| MacroKind::parse(&segment.ident.to_string()))
        else {
            return;
        };
        let span = mac
            .path
            .segments
            .last()
            .map(|segment| segment.ident.span())
            .unwrap_or_else(Span::call_site);
        let location = span_location(span);
        match parse_macro_call(kind, mac) {
            Ok(parsed) => {
                let mut upstream_ids = Vec::new();
                if parsed.kind == MacroKind::Derive {
                    for param in &parsed.closure_params {
                        if let Some(upstream) = self.resolve_binding(param) {
                            self.data_flow_edges.push(DataFlowEdge {
                                from: upstream.clone(),
                                to: parsed.note_id.clone(),
                                file: self.file.clone(),
                                line: location.0,
                            });
                            if !upstream_ids.contains(&upstream) {
                                upstream_ids.push(upstream);
                            }
                        }
                    }
                }
                self.sites.push(ScannedSite {
                    note_id: parsed.note_id,
                    kind: parsed.kind,
                    file: self.file.clone(),
                    line: location.0,
                    column: location.1,
                    arguments: split_top_level_args(mac.tokens.clone()),
                    expression: parsed.expression,
                    value: parsed.value,
                    unit: parsed.unit,
                    upstream_ids,
                });
            }
            Err(message) => {
                self.error = Some(ScanError::UnsupportedMacroSyntax {
                    file: self.file.clone(),
                    line: location.0,
                    macro_name: kind.as_str().to_string(),
                    message,
                });
            }
        }
    }
}

fn collect_admissible_range(
    item: &ItemImpl,
    file: &Path,
) -> Result<Option<AdmissibleRange>, ScanError> {
    let Some((None, trait_path, _)) = &item.trait_ else {
        return Ok(None);
    };
    let Some(trait_segment) = trait_path.segments.last() else {
        return Ok(None);
    };
    if trait_segment.ident != "Admissible" {
        return Ok(None);
    }

    let line = span_line(item.impl_token.span);
    let unit = match item.self_ty.as_ref() {
        Type::Path(type_path) => type_path
            .path
            .segments
            .last()
            .map(|segment| segment.ident.to_string()),
        _ => None,
    };
    let Some(unit) = unit else {
        return Err(ScanError::InvalidAdmissibleImplementation {
            file: file.to_path_buf(),
            line,
            unit: "<unknown>".to_string(),
            message: "expected a named unit type after `for`".to_string(),
        });
    };

    let mut min = None;
    let mut max = None;
    for impl_item in &item.items {
        let ImplItem::Const(item_const) = impl_item else {
            continue;
        };
        let name = item_const.ident.to_string();
        if name != "MIN" && name != "MAX" {
            continue;
        }
        let value = parse_admissible_const_f64(&item_const.expr).ok_or_else(|| {
            ScanError::InvalidAdmissibleImplementation {
                file: file.to_path_buf(),
                line: span_line(item_const.ident.span()),
                unit: unit.clone(),
                message: format!(
                    "`{name}` must be a numeric literal, found `{}`",
                    quote::ToTokens::to_token_stream(&item_const.expr)
                ),
            }
        })?;
        if name == "MIN" {
            min = Some(value);
        } else {
            max = Some(value);
        }
    }
    let Some(min) = min else {
        return Err(ScanError::InvalidAdmissibleImplementation {
            file: file.to_path_buf(),
            line,
            unit,
            message: "missing `const MIN: f64`".to_string(),
        });
    };
    let Some(max) = max else {
        return Err(ScanError::InvalidAdmissibleImplementation {
            file: file.to_path_buf(),
            line,
            unit,
            message: "missing `const MAX: f64`".to_string(),
        });
    };
    if min > max {
        return Err(ScanError::InvalidAdmissibleImplementation {
            file: file.to_path_buf(),
            line,
            unit,
            message: format!("MIN ({min}) must not exceed MAX ({max})"),
        });
    }
    Ok(Some(AdmissibleRange {
        unit,
        min,
        max,
        file: file.to_path_buf(),
        line,
    }))
}

fn parse_admissible_const_f64(expr: &Expr) -> Option<f64> {
    match expr {
        Expr::Lit(literal) => match &literal.lit {
            Lit::Float(value) => value.base10_parse::<f64>().ok(),
            Lit::Int(value) => value
                .base10_parse::<i64>()
                .map(|integer| integer as f64)
                .or_else(|_| value.base10_parse::<u64>().map(|integer| integer as f64))
                .or_else(|_| value.base10_parse::<f64>())
                .ok(),
            _ => None,
        },
        Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Neg(_)) => {
            parse_admissible_const_f64(&unary.expr).map(|value| -value)
        }
        Expr::Paren(paren) => parse_admissible_const_f64(&paren.expr),
        Expr::Group(group) => parse_admissible_const_f64(&group.expr),
        _ => None,
    }
}

fn direct_macro_target(expr: &Expr) -> Option<(String, MacroKind)> {
    match expr {
        Expr::Macro(expr_macro) => {
            let kind = expr_macro
                .mac
                .path
                .segments
                .last()
                .and_then(|segment| MacroKind::parse(&segment.ident.to_string()))?;
            let parsed = parse_macro_call(kind, &expr_macro.mac).ok()?;
            Some((parsed.note_id, parsed.kind))
        }
        Expr::Paren(paren) => direct_macro_target(&paren.expr),
        Expr::Group(group) => direct_macro_target(&group.expr),
        _ => None,
    }
}

struct ParsedCall {
    note_id: String,
    kind: MacroKind,
    expression: String,
    value: Value,
    unit: Option<String>,
    closure_params: Vec<String>,
}

struct DecidedArgs {
    id: LitStr,
    value: Expr,
}

impl Parse for DecidedArgs {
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

struct OpenArgs {
    id: LitStr,
    value: Expr,
}

impl Parse for OpenArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let id: LitStr = input.parse()?;
        input.parse::<Token![,]>()?;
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

struct DeriveArgs {
    id: LitStr,
    closure: ExprClosure,
}

impl Parse for DeriveArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let id: LitStr = input.parse()?;
        input.parse::<Token![,]>()?;
        let expression: Expr = input.parse()?;
        if input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
        }
        if !input.is_empty() {
            return Err(input.error("unexpected tokens after derive! arguments"));
        }
        match expression {
            Expr::Closure(closure) => Ok(Self { id, closure }),
            other => Err(syn::Error::new_spanned(
                other,
                "derive! expects a closure like |upstream_a, upstream_b| expression",
            )),
        }
    }
}

fn parse_macro_call(kind: MacroKind, mac: &Macro) -> Result<ParsedCall, String> {
    match kind {
        MacroKind::Decided => {
            let args: DecidedArgs =
                syn::parse2(mac.tokens.clone()).map_err(|err| err.to_string())?;
            let expression_expr = args.value;
            let (value, unit) = parse_value_expression(&expression_expr);
            Ok(ParsedCall {
                note_id: args.id.value(),
                kind,
                expression: expression_expr.to_token_stream().to_string(),
                value,
                unit,
                closure_params: Vec::new(),
            })
        }
        MacroKind::Open => {
            let args: OpenArgs = syn::parse2(mac.tokens.clone()).map_err(|err| err.to_string())?;
            let expression_expr = args.value;
            let (value, unit) = parse_value_expression(&expression_expr);
            Ok(ParsedCall {
                note_id: args.id.value(),
                kind,
                expression: expression_expr.to_token_stream().to_string(),
                value,
                unit,
                closure_params: Vec::new(),
            })
        }
        MacroKind::Derive => {
            let args: DeriveArgs =
                syn::parse2(mac.tokens.clone()).map_err(|err| err.to_string())?;
            let mut closure_params = Vec::new();
            for pattern in &args.closure.inputs {
                match pattern {
                    Pat::Ident(pat_ident) if pat_ident.subpat.is_none() => {
                        closure_params.push(pat_ident.ident.to_string());
                    }
                    other => {
                        return Err(format!(
                            "derive! closure parameters must be simple identifiers, found `{}`",
                            other.to_token_stream()
                        ));
                    }
                }
            }
            let body = args.closure.body;
            let expression = body.to_token_stream().to_string();
            Ok(ParsedCall {
                note_id: args.id.value(),
                kind,
                value: Value::String(expression.clone()),
                expression,
                unit: None,
                closure_params,
            })
        }
    }
}

fn parse_value_expression(expr: &Expr) -> (Value, Option<String>) {
    match expr {
        Expr::Lit(literal) => (literal_to_json(&literal.lit), None),
        Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Neg(_)) => {
            let (value, unit) = parse_value_expression(&unary.expr);
            let negated = match value {
                Value::Number(number) => {
                    if let Some(integer) = number.as_i64() {
                        Value::Number(Number::from(-integer))
                    } else if let Some(float) = number.as_f64() {
                        json_number_f64(-float)
                            .unwrap_or_else(|| Value::String(format!("-{number}")))
                    } else {
                        Value::String(format!("-{number}"))
                    }
                }
                other => Value::String(format!("-{}", value_to_text(&other))),
            };
            (negated, unit)
        }
        Expr::Call(call) => {
            if call.args.len() == 1 {
                if let Some(unit) = path_last_ident(&call.func) {
                    let (value, _inner_unit) = parse_value_expression(&call.args[0]);
                    return (value, Some(unit));
                }
            }
            (expression_string(expr), None)
        }
        Expr::Path(path) => {
            let segments: Vec<String> = path
                .path
                .segments
                .iter()
                .map(|segment| segment.ident.to_string())
                .collect();
            if segments.len() >= 2 {
                let unit = segments[segments.len() - 2].clone();
                let value = segments.last().cloned().unwrap_or_default();
                (Value::String(value), Some(unit))
            } else if let Some(value) = segments.first() {
                (Value::String(value.clone()), None)
            } else {
                (expression_string(expr), None)
            }
        }
        Expr::Struct(structure) => {
            let unit = structure
                .path
                .segments
                .last()
                .map(|segment| segment.ident.to_string());
            if structure.fields.len() == 1 {
                let (value, _) = parse_value_expression(&structure.fields[0].expr);
                return (value, unit);
            }
            (expression_string(expr), unit)
        }
        Expr::Paren(paren) => parse_value_expression(&paren.expr),
        Expr::Group(group) => parse_value_expression(&group.expr),
        Expr::Reference(reference) => parse_value_expression(&reference.expr),
        _ => (expression_string(expr), None),
    }
}

fn path_last_ident(expr: &Expr) -> Option<String> {
    if let Expr::Path(path) = expr {
        path.path
            .segments
            .last()
            .map(|segment| segment.ident.to_string())
    } else {
        None
    }
}

fn literal_to_json(literal: &Lit) -> Value {
    match literal {
        Lit::Str(value) => Value::String(value.value()),
        Lit::Bool(value) => Value::Bool(value.value),
        Lit::Int(value) => value
            .base10_parse::<i64>()
            .map(|integer| Value::Number(Number::from(integer)))
            .or_else(|_| {
                value
                    .base10_parse::<u64>()
                    .map(|integer| Value::Number(Number::from(integer)))
            })
            .unwrap_or_else(|_| Value::String(value.to_string())),
        Lit::Float(value) => value
            .base10_parse::<f64>()
            .ok()
            .and_then(json_number_f64)
            .unwrap_or_else(|| Value::String(value.to_string())),
        Lit::Char(value) => Value::String(value.value().to_string()),
        Lit::Byte(value) => Value::Number(Number::from(value.value())),
        Lit::ByteStr(value) => Value::String(String::from_utf8_lossy(&value.value()).into_owned()),
        _ => Value::String(literal.to_token_stream().to_string()),
    }
}

fn json_number_f64(value: f64) -> Option<Value> {
    Number::from_f64(value).map(Value::Number)
}

fn expression_string(expr: &Expr) -> Value {
    Value::String(expr.to_token_stream().to_string())
}

fn value_to_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn split_top_level_args(tokens: TokenStream) -> Vec<String> {
    let mut args = Vec::new();
    let mut current: Vec<TokenTree> = Vec::new();
    let mut inside_closure_params = false;
    for token in tokens {
        match &token {
            TokenTree::Punct(punct) if punct.as_char() == '|' => {
                inside_closure_params = !inside_closure_params;
                current.push(token);
            }
            TokenTree::Punct(punct) if punct.as_char() == ',' && !inside_closure_params => {
                if !current.is_empty() {
                    let stream: TokenStream = current.drain(..).collect();
                    args.push(stream.to_string());
                }
            }
            _ => current.push(token),
        }
    }
    if !current.is_empty() {
        let stream: TokenStream = current.into_iter().collect();
        args.push(stream.to_string());
    }
    args
}

fn span_line(span: Span) -> usize {
    let start = span.start();
    if start.line == 0 {
        1
    } else {
        start.line
    }
}

fn span_location(span: Span) -> (usize, usize) {
    let start = span.start();
    let line = if start.line == 0 { 1 } else { start.line };
    (line, start.column + 1)
}
