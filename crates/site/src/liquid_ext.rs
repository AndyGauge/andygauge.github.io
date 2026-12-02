//! The Jekyll pieces Liquid itself doesn't ship: `markdownify`, `xml_escape`,
//! `date_to_string`, `date_to_xmlschema`, `group_by`, a dynamic `include`, and
//! `post_url`. Also a partials compiler that parses `_includes/` in parallel.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;

use liquid_core::error::ResultLiquidExt;
use liquid_core::model::{Object, Value, ValueView};
use liquid_core::parser;
use liquid_core::partials::{PartialCompiler, PartialSource};
use liquid_core::runtime::{PartialStore, StackFrame};
use liquid_core::{
    Display_filter, Error, Expression, Filter, FilterParameters, FilterReflection,
    FromFilterParameters, Language, ParseFilter, ParseTag, Renderable, Result, Runtime,
    TagReflection, TagTokenIter,
};

use rayon::prelude::*;

use crate::markdown;

pub fn parser(post_urls: Arc<HashMap<String, String>>, partials: ParallelCompiler) -> anyhow::Result<liquid::Parser> {
    Ok(liquid::ParserBuilder::with_stdlib()
        .filter(liquid_lib::jekyll::Slugify)
        .filter(Markdownify)
        .filter(XmlEscape)
        .filter(DateToString)
        .filter(DateToXmlSchema)
        .filter(GroupBy)
        .tag(IncludeTag)
        .tag(PostUrlTag(post_urls))
        .partials(partials)
        .build()?)
}

/// liquid's `EagerCompiler`, but parsing every partial on its own rayon task.
#[derive(Debug, Default)]
pub struct ParallelCompiler {
    sources: HashMap<String, String>,
}

impl ParallelCompiler {
    pub fn add(&mut self, name: &str, source: &str) {
        self.sources.insert(name.to_string(), source.to_string());
    }
}

impl PartialSource for ParallelCompiler {
    fn contains(&self, name: &str) -> bool {
        self.sources.contains_key(name)
    }

    fn names(&self) -> Vec<&str> {
        self.sources.keys().map(String::as_str).collect()
    }

    fn try_get<'a>(&'a self, name: &str) -> Option<Cow<'a, str>> {
        self.sources.get(name).map(|s| Cow::Borrowed(s.as_str()))
    }
}

impl PartialCompiler for ParallelCompiler {
    fn compile(self, language: Arc<Language>) -> Result<Box<dyn PartialStore + Send + Sync>> {
        let store = self
            .sources
            .par_iter()
            .map(|(name, source)| {
                let template = parser::parse(source, &language).map(|t| {
                    let t: Arc<dyn Renderable> = Arc::new(liquid_core::runtime::Template::new(t));
                    t
                });
                (name.clone(), template)
            })
            .collect();
        Ok(Box::new(ParallelStore { store }))
    }

    fn source(&self) -> &dyn PartialSource {
        self
    }
}

#[derive(Debug)]
struct ParallelStore {
    store: HashMap<String, Result<Arc<dyn Renderable>>>,
}

impl PartialStore for ParallelStore {
    fn contains(&self, name: &str) -> bool {
        self.store.contains_key(name)
    }

    fn names(&self) -> Vec<&str> {
        self.store.keys().map(String::as_str).collect()
    }

    fn try_get(&self, name: &str) -> Option<Arc<dyn Renderable>> {
        self.store.get(name).and_then(|r| r.clone().ok())
    }

    fn get(&self, name: &str) -> Result<Arc<dyn Renderable>> {
        match self.store.get(name) {
            Some(result) => result.clone(),
            None => {
                let mut available = self.names();
                available.sort_unstable();
                Err(Error::with_msg("Unknown partial-template")
                    .context("requested partial", name.to_owned())
                    .context("available partials", available.join(", ")))
            }
        }
    }
}

fn date_of(input: &dyn ValueView) -> Result<liquid_core::model::DateTime> {
    input
        .as_scalar()
        .and_then(|s| s.to_date_time())
        .ok_or_else(|| Error::with_msg("expected a date").context("input", input.source().to_string()))
}

#[derive(Clone, ParseFilter, FilterReflection)]
#[filter(name = "markdownify", description = "Render Markdown to HTML.", parsed(MarkdownifyFilter))]
pub struct Markdownify;

#[derive(Debug, Default, Display_filter)]
#[name = "markdownify"]
struct MarkdownifyFilter;

impl Filter for MarkdownifyFilter {
    fn evaluate(&self, input: &dyn ValueView, _runtime: &dyn Runtime) -> Result<Value> {
        Ok(Value::scalar(markdown::render(&input.to_kstr())))
    }
}

#[derive(Clone, ParseFilter, FilterReflection)]
#[filter(name = "xml_escape", description = "Escape text for XML.", parsed(XmlEscapeFilter))]
pub struct XmlEscape;

#[derive(Debug, Default, Display_filter)]
#[name = "xml_escape"]
struct XmlEscapeFilter;

impl Filter for XmlEscapeFilter {
    fn evaluate(&self, input: &dyn ValueView, _runtime: &dyn Runtime) -> Result<Value> {
        let s = markdown::escape_html(&input.to_kstr()).replace('\'', "&#39;");
        Ok(Value::scalar(s))
    }
}

#[derive(Clone, ParseFilter, FilterReflection)]
#[filter(name = "date_to_string", description = "Format as `01 Dec 2026`.", parsed(DateToStringFilter))]
pub struct DateToString;

#[derive(Debug, Default, Display_filter)]
#[name = "date_to_string"]
struct DateToStringFilter;

impl Filter for DateToStringFilter {
    fn evaluate(&self, input: &dyn ValueView, _runtime: &dyn Runtime) -> Result<Value> {
        let date = date_of(input)?;
        Ok(Value::scalar(date.format("%d %b %Y").map_err(|e| Error::with_msg(e.to_string()))?))
    }
}

#[derive(Clone, ParseFilter, FilterReflection)]
#[filter(name = "date_to_xmlschema", description = "Format as ISO 8601.", parsed(DateToXmlSchemaFilter))]
pub struct DateToXmlSchema;

#[derive(Debug, Default, Display_filter)]
#[name = "date_to_xmlschema"]
struct DateToXmlSchemaFilter;

impl Filter for DateToXmlSchemaFilter {
    fn evaluate(&self, input: &dyn ValueView, _runtime: &dyn Runtime) -> Result<Value> {
        let date = date_of(input)?;
        Ok(Value::scalar(
            date.format("%Y-%m-%dT%H:%M:%S%:z").map_err(|e| Error::with_msg(e.to_string()))?,
        ))
    }
}

#[derive(Debug, FilterParameters)]
struct GroupByArgs {
    #[parameter(description = "The property to group by.", arg_type = "str")]
    property: Expression,
}

#[derive(Clone, ParseFilter, FilterReflection)]
#[filter(
    name = "group_by",
    description = "Group an array of objects by a property, in first-seen order.",
    parameters(GroupByArgs),
    parsed(GroupByFilter)
)]
pub struct GroupBy;

#[derive(Debug, FromFilterParameters, Display_filter)]
#[name = "group_by"]
struct GroupByFilter {
    #[parameters]
    args: GroupByArgs,
}

impl Filter for GroupByFilter {
    fn evaluate(&self, input: &dyn ValueView, runtime: &dyn Runtime) -> Result<Value> {
        let args = self.args.evaluate(runtime)?;
        let array = input
            .as_array()
            .ok_or_else(|| Error::with_msg("group_by expects an array"))?;
        let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
        for item in array.values() {
            let name = item
                .as_object()
                .and_then(|o| o.get(&args.property))
                .map(|v| v.to_kstr().to_string())
                .unwrap_or_default();
            match groups.iter_mut().find(|(n, _)| *n == name) {
                Some((_, items)) => items.push(item.to_value()),
                None => groups.push((name, vec![item.to_value()])),
            }
        }
        Ok(Value::Array(
            groups
                .into_iter()
                .map(|(name, items)| {
                    let mut group = Object::new();
                    group.insert("size".into(), Value::scalar(items.len() as i64));
                    group.insert("name".into(), Value::scalar(name));
                    group.insert("items".into(), Value::Array(items));
                    Value::Object(group)
                })
                .collect(),
        ))
    }
}

/// Jekyll-style `{% include file.html %}`. A name ending in `.html` is a literal
/// file; anything else is evaluated as a variable, so data can pick the partial:
/// `{% include section.include %}`.
#[derive(Clone, Copy)]
struct IncludeTag;

impl TagReflection for IncludeTag {
    fn tag(&self) -> &'static str {
        "include"
    }
    fn description(&self) -> &'static str {
        "Render a partial from _includes/."
    }
}

impl ParseTag for IncludeTag {
    fn parse(&self, mut arguments: TagTokenIter<'_>, _options: &Language) -> Result<Box<dyn Renderable>> {
        let token = arguments.expect_next("partial name expected")?;
        let raw = token.as_str().to_string();
        let partial = if raw.ends_with(".html") {
            Expression::with_literal(raw.trim_matches(['"', '\'']).to_string())
        } else {
            token.expect_value().into_result()?
        };
        arguments.expect_nothing()?;
        Ok(Box::new(Include { partial }))
    }

    fn reflection(&self) -> &dyn TagReflection {
        self
    }
}

#[derive(Debug)]
struct Include {
    partial: Expression,
}

impl Renderable for Include {
    fn render_to(&self, writer: &mut dyn Write, runtime: &dyn Runtime) -> Result<()> {
        let name = self.partial.evaluate(runtime)?.render().to_string();
        let scope = StackFrame::new(runtime, Object::new());
        scope
            .partials()
            .get(&name)
            .trace_with(|| format!("{{% include {name} %}}").into())?
            .render_to(writer, &scope)
            .trace_with(|| format!("{{% include {name} %}}").into())
    }
}

/// `{% post_url 2026-10-03-comprehensive-sentinel-tests %}` -> that post's URL.
#[derive(Clone)]
struct PostUrlTag(Arc<HashMap<String, String>>);

impl TagReflection for PostUrlTag {
    fn tag(&self) -> &'static str {
        "post_url"
    }
    fn description(&self) -> &'static str {
        "Link to a post by its file name."
    }
}

impl ParseTag for PostUrlTag {
    fn parse(&self, arguments: TagTokenIter<'_>, _options: &Language) -> Result<Box<dyn Renderable>> {
        // The tokenizer splits `2026-10-03-slug` into `2026`, `-10`, ...; glue it back.
        let name: String = arguments.map(|t| t.as_str().to_string()).collect();
        let url = self
            .0
            .get(&name)
            .ok_or_else(|| Error::with_msg("post_url: no such post").context("post", name.clone()))?;
        Ok(Box::new(Literal(url.clone())))
    }

    fn reflection(&self) -> &dyn TagReflection {
        self
    }
}

#[derive(Debug)]
struct Literal(String);

impl Renderable for Literal {
    fn render_to(&self, writer: &mut dyn Write, _runtime: &dyn Runtime) -> Result<()> {
        writer.write_all(self.0.as_bytes()).map_err(|e| Error::with_msg(e.to_string()))
    }
}
