use crate::ast::{Expr, ExprKind};
use crate::lexer::Comment;
use crate::source::{SourceFile, Span};

const WIDTH: usize = 88;

pub fn format_program(expressions: &[Expr]) -> String {
    let mut output = expressions
        .iter()
        .map(|expression| format_expr(expression, 0))
        .collect::<Vec<_>>()
        .join("\n\n");
    if !output.is_empty() {
        output.push('\n');
    }
    output
}

pub fn format_expr(expression: &Expr, indent: usize) -> String {
    let flat = expression.flat();
    let ExprKind::List(items) = &expression.kind else {
        return flat;
    };
    if items.is_empty() {
        return "()".to_owned();
    }
    if let Some(special) = format_special(items, indent) {
        return special;
    }
    if flat.len() + indent * 2 <= WIDTH && !flat.contains('\n') {
        return flat;
    }

    let mut output = String::new();
    output.push('(');
    output.push_str(&format_expr(&items[0], indent + 1));
    for item in &items[1..] {
        let formatted = format_expr(item, indent + 1);
        let last_line_len = output.rsplit('\n').next().unwrap_or("").len();
        if !formatted.contains('\n') && last_line_len + 1 + formatted.len() <= WIDTH {
            output.push(' ');
            output.push_str(&formatted);
        } else {
            output.push('\n');
            output.push_str(&"  ".repeat(indent + 1));
            output.push_str(&formatted);
        }
    }
    output.push(')');
    output
}

pub fn format_program_with_comments(
    expressions: &[Expr],
    comments: &[Comment],
    source: &SourceFile,
) -> String {
    if comments.is_empty() {
        return format_program(expressions);
    }

    let mut formatter = Formatter {
        comments,
        consumed: vec![false; comments.len()],
    };

    let mut chunks = Vec::new();
    let mut previous_end = 0usize;
    let mut previous_end_line = 1usize;

    for (expression_index, expression) in expressions.iter().enumerate() {
        let next_start = expressions
            .get(expression_index + 1)
            .map(|next| next.span.start)
            .unwrap_or(source.text.len());
        let mut chunk_lines = Vec::new();

        for (index, comment) in comments.iter().enumerate() {
            if formatter.consumed[index]
                || comment.span.start < previous_end
                || comment.span.start >= expression.span.start
            {
                continue;
            }
            let previous_line = source.line_col(comment.span.start).0 == previous_end_line;
            if expression_index > 0 && !comment.whole_line && previous_line {
                continue;
            }
            chunk_lines.push(comment.text.trim_end().to_owned());
            formatter.consumed[index] = true;
        }

        let mut formatted_expression = formatter.format_expr(expression, 0);
        let expression_end_line = source.line_col(expression.span.end).0;
        for (index, comment) in comments.iter().enumerate() {
            if formatter.consumed[index]
                || comment.whole_line
                || comment.span.start < expression.span.end
                || comment.span.start >= next_start
            {
                continue;
            }
            if source.line_col(comment.span.start).0 == expression_end_line {
                formatted_expression.push_str("  ");
                formatted_expression.push_str(comment.text.trim_end());
                formatter.consumed[index] = true;
                break;
            }
        }
        chunk_lines.push(formatted_expression);
        chunks.push(chunk_lines.join("\n"));
        previous_end = expression.span.end;
        previous_end_line = expression_end_line;
    }

    let remaining = comments
        .iter()
        .enumerate()
        .filter(|(index, _)| !formatter.consumed[*index])
        .map(|(_, comment)| comment.text.trim_end().to_owned())
        .collect::<Vec<_>>();
    if !remaining.is_empty() {
        chunks.push(remaining.join("\n"));
    }

    let mut output = chunks.join("\n\n");
    if !output.is_empty() {
        output.push('\n');
    }
    output
}

/// Parse a UTF-8 byte range formatted as `START:END` or `START..END`.
pub fn parse_byte_range(raw: &str) -> Result<(usize, usize), String> {
    let (a, b) = raw
        .split_once(':')
        .or_else(|| raw.split_once(".."))
        .ok_or_else(|| format!("invalid --range '{}'; expected START:END", raw))?;
    let start = a
        .trim()
        .parse::<usize>()
        .map_err(|_| format!("invalid range start '{}' in '{}'", a, raw))?;
    let end = b
        .trim()
        .parse::<usize>()
        .map_err(|_| format!("invalid range end '{}' in '{}'", b, raw))?;
    if end < start {
        return Err(format!("invalid --range '{}'; end < start", raw));
    }
    Ok((start, end))
}

/// Format only top-level expressions whose spans intersect `[start_byte, end_byte)`,
/// leaving all surrounding bytes strictly untouched.
pub fn format_range_with_comments(
    expressions: &[Expr],
    comments: &[Comment],
    source: &SourceFile,
    start_byte: usize,
    end_byte: usize,
) -> String {
    let clamped_start = start_byte.min(source.text.len());
    let clamped_end = end_byte.max(clamped_start).min(source.text.len());
    let intersecting: Vec<&Expr> = expressions
        .iter()
        .filter(|expr| expr.span.end > clamped_start && expr.span.start < clamped_end)
        .collect();
    if intersecting.is_empty() {
        return source.text.clone();
    }
    let range_start = intersecting.first().unwrap().span.start;
    let range_end = intersecting.last().unwrap().span.end;
    let sub_exprs: Vec<Expr> = intersecting.into_iter().cloned().collect();
    let sub_comments: Vec<Comment> = comments
        .iter()
        .filter(|c| c.span.start >= range_start && c.span.end <= range_end)
        .cloned()
        .collect();
    let mut formatted = format_program_with_comments(&sub_exprs, &sub_comments, source);
    if formatted.ends_with('\n') && !source.text[range_start..range_end].ends_with('\n') {
        formatted.pop();
    }
    let mut out = String::with_capacity(
        range_start + formatted.len() + source.text.len().saturating_sub(range_end),
    );
    out.push_str(&source.text[..range_start]);
    out.push_str(&formatted);
    out.push_str(&source.text[range_end..]);
    out
}

/// Comment-aware formatting state. Comments are consumed strictly in
/// position order as the recursive layout reaches them: whole-line comments
/// take their own line at the indentation of the position they precede,
/// trailing comments append to the line they follow, and any list containing
/// comments is forced multiline because a flat line cannot hold them.
struct Formatter<'a> {
    comments: &'a [Comment],
    consumed: Vec<bool>,
}

impl Formatter<'_> {
    /// Whether any unconsumed comment starts within `span`. Containment in a
    /// node's span forces multiline layout all the way up, because the flat
    /// rendering of an ancestor cannot represent the line breaks comments
    /// require.
    fn has_comments_in(&self, span: Span) -> bool {
        self.comments.iter().enumerate().any(|(index, comment)| {
            !self.consumed[index]
                && comment.span.start >= span.start
                && comment.span.start < span.end
        })
    }

    /// Whether a comment falls strictly inside `list`'s own gaps rather than
    /// inside one of its items. Only gap comments belong to this layout
    /// level; item interiors are consumed by recursion.
    fn gap_comments_before(&self, position: usize, span_start: usize) -> Vec<usize> {
        self.comments
            .iter()
            .enumerate()
            .filter(|(index, comment)| {
                !self.consumed[*index]
                    && comment.span.start >= span_start
                    && comment.span.start < position
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// Emit the comments in one gap. Whole-line comments become their own
    /// lines at `indent`; trailing comments append to the current last line.
    /// Returns the text to splice before the next item, including leading
    /// newline/indentation when the next item must start a fresh line.
    fn render_gap(
        &mut self,
        output: &mut String,
        gap: &[usize],
        indent: usize,
        force_break: &mut bool,
    ) {
        for &index in gap {
            let comment = &self.comments[index];
            self.consumed[index] = true;
            if comment.whole_line {
                output.push('\n');
                output.push_str(&"  ".repeat(indent));
                output.push_str(comment.text.trim_end());
                *force_break = true;
            } else {
                output.push_str("  ");
                output.push_str(comment.text.trim_end());
                *force_break = true;
            }
        }
    }

    fn format_expr(&mut self, expression: &Expr, indent: usize) -> String {
        if !self.has_comments_in(expression.span) {
            return format_expr(expression, indent);
        }
        let ExprKind::List(items) = &expression.kind else {
            return expression.flat();
        };
        if items.is_empty() {
            // An empty list can still hold comments in its single interior
            // gap; they force the delimiters apart like any other gap.
            let mut force_break = false;
            let gap = self.gap_comments_before(expression.span.end, expression.span.start + 1);
            if gap.is_empty() {
                return "()".to_owned();
            }
            let mut output = String::from("(");
            self.render_gap(&mut output, &gap, indent + 1, &mut force_break);
            output.push('\n');
            output.push_str(&"  ".repeat(indent + 1));
            output.push(')');
            return output;
        }
        self.format_list(items, expression.span, indent)
    }

    /// Multiline layout with gap comments. Items are packed exactly as in
    /// the comment-free generic layout, except that any comment forces the
    /// following item onto a fresh line. Comments in the final gap before
    /// the closing delimiter push the delimiter onto its own line, since
    /// nothing may follow a comment on its line.
    fn format_list(&mut self, items: &[Expr], span: Span, indent: usize) -> String {
        // Special forms keep their canonical shape — a flat prefix with one
        // body item per line — unless a comment lands inside the prefix
        // region, in which case the generic layout handles it uniformly.
        if let Some(body_start) = special_shape(items) {
            // The prefix region ends where the last header item does; the
            // gap between header and body belongs to the body layout, where
            // a trailing comment correctly appends to the prefix line. Gap
            // comments inside the prefix region itself have no layout
            // positions in the flat join, so they alone force the generic
            // fallback; comments inside prefix items are handled by
            // recursion, letting documented bindings keep the special shape.
            let prefix_region_end = items[body_start - 1].span.end;
            let prefix_has_gap_comments = self
                .gap_comments_before(prefix_region_end, span.start + 1)
                .iter()
                .any(|&index| {
                    // Only true gaps count: comments inside prefix items are
                    // handled when the items themselves are formatted.
                    !items[..body_start].iter().any(|item| {
                        self.comments[index].span.start >= item.span.start
                            && self.comments[index].span.start < item.span.end
                    })
                });
            if !prefix_has_gap_comments {
                let prefix = items[..body_start]
                    .iter()
                    .map(|item| self.format_expr(item, indent + 1))
                    .collect::<Vec<_>>()
                    .join(" ");
                let first_line = prefix.split('\n').next().unwrap_or("");
                if first_line.len() + indent * 2 < WIDTH {
                    return self.format_special_layout(items, body_start, &prefix, span, indent);
                }
            } else {
                return self.format_special_header_comments(items, body_start, span, indent);
            }
        }

        let item_indent = indent + 1;
        let mut output = String::new();
        output.push('(');
        let mut force_break = false;
        let mut cursor = span.start + 1;

        for (item_index, item) in items.iter().enumerate() {
            let gap = self.gap_comments_before(item.span.start, cursor);
            self.render_gap(&mut output, &gap, item_indent, &mut force_break);
            let formatted = self.format_expr(item, item_indent);
            if item_index == 0 && !force_break {
                output.push_str(&formatted);
                force_break = false;
                cursor = item.span.end;
                continue;
            }
            let last_line_len = output.rsplit('\n').next().unwrap_or("").len();
            if !force_break
                && !formatted.contains('\n')
                && last_line_len + 1 + formatted.len() <= WIDTH
            {
                output.push(' ');
                output.push_str(&formatted);
            } else {
                output.push('\n');
                output.push_str(&"  ".repeat(item_indent));
                output.push_str(&formatted);
            }
            force_break = false;
            cursor = item.span.end;
        }

        let final_gap = self.gap_comments_before(span.end, cursor);
        if final_gap.is_empty() {
            output.push(')');
        } else {
            self.render_gap(&mut output, &final_gap, item_indent, &mut force_break);
            output.push('\n');
            output.push_str(&"  ".repeat(item_indent));
            output.push(')');
        }
        output
    }

    /// Preserve canonical one-body-item-per-line special-form layout even when
    /// comments appear between header items.
    fn format_special_header_comments(
        &mut self,
        items: &[Expr],
        body_start: usize,
        span: Span,
        indent: usize,
    ) -> String {
        let item_indent = indent + 1;
        let mut output = String::new();
        output.push('(');
        let mut force_break = false;
        let mut cursor = span.start + 1;

        for (item_index, item) in items[..body_start].iter().enumerate() {
            let gap = self.gap_comments_before(item.span.start, cursor);
            self.render_gap(&mut output, &gap, item_indent, &mut force_break);
            let formatted = self.format_expr(item, item_indent);
            if item_index == 0 && !force_break {
                output.push_str(&formatted);
            } else {
                let last_line_len = output.rsplit('\n').next().unwrap_or("").len();
                if !force_break
                    && !formatted.contains('\n')
                    && last_line_len + 1 + formatted.len() <= WIDTH
                {
                    output.push(' ');
                    output.push_str(&formatted);
                } else {
                    output.push('\n');
                    output.push_str(&"  ".repeat(item_indent));
                    output.push_str(&formatted);
                }
            }
            force_break = false;
            cursor = item.span.end;
        }

        for item in &items[body_start..] {
            let gap = self.gap_comments_before(item.span.start, cursor);
            self.render_gap(&mut output, &gap, item_indent, &mut force_break);
            let formatted = self.format_expr(item, item_indent);
            output.push('\n');
            output.push_str(&"  ".repeat(item_indent));
            output.push_str(&formatted);
            force_break = false;
            cursor = item.span.end;
        }

        let final_gap = self.gap_comments_before(span.end, cursor);
        if final_gap.is_empty() {
            output.push(')');
        } else {
            self.render_gap(&mut output, &final_gap, item_indent, &mut force_break);
            output.push('\n');
            output.push_str(&"  ".repeat(item_indent));
            output.push(')');
        }
        output
    }

    /// Canonical special-form layout: the flat prefix on the first line,
    /// then one body item per line, with gap comments preserving their
    /// positions relative to the items they annotate.
    fn format_special_layout(
        &mut self,
        items: &[Expr],
        body_start: usize,
        prefix: &str,
        span: Span,
        indent: usize,
    ) -> String {
        let item_indent = indent + 1;
        let mut output = String::new();
        output.push('(');
        output.push_str(prefix);
        let mut force_break = false;
        let mut cursor = items[body_start - 1].span.end;

        for item in &items[body_start..] {
            let gap = self.gap_comments_before(item.span.start, cursor);
            self.render_gap(&mut output, &gap, item_indent, &mut force_break);
            let formatted = self.format_expr(item, item_indent);
            output.push('\n');
            output.push_str(&"  ".repeat(item_indent));
            output.push_str(&formatted);
            force_break = false;
            cursor = item.span.end;
        }

        let final_gap = self.gap_comments_before(span.end, cursor);
        if final_gap.is_empty() {
            output.push(')');
        } else {
            self.render_gap(&mut output, &final_gap, item_indent, &mut force_break);
            output.push('\n');
            output.push_str(&"  ".repeat(item_indent));
            output.push(')');
        }
        output
    }
}

fn fn_header_body_start(head: &str, items: &[Expr]) -> Option<usize> {
    let public = items.get(1).is_some_and(|item| item.is_symbol("pub"));
    let base = usize::from(public);
    if head != "defgen" && items.len() >= 3 + base && is_multi_arity_clause_fmt(&items[2 + base]) {
        return Some(2 + base);
    }
    if items.len() < 5 + base {
        return None;
    }
    let has_type_params = items
        .get(2 + base)
        .and_then(Expr::as_list)
        .is_some_and(|parameters| {
            !parameters.is_empty()
                && parameters
                    .iter()
                    .all(|parameter| parameter.as_symbol().is_some())
        });
    let param_index = 2 + base + usize::from(has_type_params);
    let mut body_index = param_index + 2;
    if items
        .get(body_index)
        .is_some_and(|expr| expr.head_symbol() == Some("effects"))
    {
        body_index += 1;
    }
    (items.len() > body_index).then_some(body_index)
}

fn format_enum_variant(variant: &Expr, indent: usize) -> String {
    let flat = variant.flat();
    if flat.len() + indent * 2 <= WIDTH && !flat.contains('\n') {
        return flat;
    }
    let Some(items) = variant.as_list() else {
        return flat;
    };
    if items.len() <= 2 {
        return flat;
    }
    let mut output = format!("({}", items[0].flat());
    for field in &items[1..] {
        output.push('\n');
        output.push_str(&"  ".repeat(indent + 1));
        output.push_str(&format_expr(field, indent + 1));
    }
    output.push(')');
    output
}

fn format_letrec_binding(binding: &Expr, indent: usize) -> String {
    let flat = binding.flat();
    if flat.len() + indent * 2 <= WIDTH && !flat.contains('\n') {
        return flat;
    }
    let Some(items) = binding.as_list() else {
        return flat;
    };
    if items.len() < 4 {
        return format_expr(binding, indent);
    }
    let header = format!(
        "({} {} {}",
        items[0].flat(),
        items[1].flat(),
        items[2].flat()
    );
    if header.len() + indent * 2 <= WIDTH {
        let mut output = header;
        for body in &items[3..] {
            output.push('\n');
            output.push_str(&"  ".repeat(indent + 1));
            output.push_str(&format_expr(body, indent + 1));
        }
        output.push(')');
        return output;
    }
    format_expr(binding, indent)
}

fn special_shape(items: &[Expr]) -> Option<usize> {
    let head = items.first()?.as_symbol()?;
    match head {
        "defn" | "defasync" | "defgen" if items.len() >= 3 => fn_header_body_start(head, items),
        // (defexport js|c name ((param Type) ...) ReturnType body ...)
        "defexport" if items.len() > 5 => Some(5),
        "deftrait" if items.len() >= 3 => {
            let public = items[1].is_symbol("pub");
            let body_index = if public { 3 } else { 2 };
            (items.len() > body_index).then_some(body_index)
        }
        "impl" if items.len() > 4 && items[2].is_symbol("for") => Some(4),
        "defstruct" | "defenum" if items.len() >= 2 => {
            let public = items.get(1).is_some_and(|item| item.is_symbol("pub"));
            let body_index = if public { 3 } else { 2 };
            (items.len() > body_index).then_some(body_index)
        }
        "deftest" | "cfg" if items.len() >= 2 => Some(2),
        "cfg-if" if items.len() >= 2 => Some(1),
        "defmacro" | "defsyntax" | "defproc" if items.len() == 4 || items.len() == 5 => {
            let public = items[1].is_symbol("pub");
            let body_index = if public { 4 } else { 3 };
            (items.len() == body_index + 1).then_some(body_index)
        }
        "defconst" | "deftype" if items.len() == 4 || items.len() == 5 => {
            let public = items[1].is_symbol("pub");
            let body_index = if public { 4 } else { 3 };
            (items.len() == body_index + 1).then_some(body_index)
        }
        "deftype" if items.len() == 3 => Some(2),
        "if" if items.len() == 4 => Some(2),
        "match" | "case" | "while" | "for" | "let" | "let*" | "letrec" | "unwind-protect"
            if items.len() >= 3 =>
        {
            Some(2)
        }
        "define" if items.len() >= 4 && items[1].as_list().is_some() => Some(3),
        "do" if items.len() > 2 => Some(1),
        _ => None,
    }
}

fn is_multi_arity_clause_fmt(expr: &Expr) -> bool {
    expr.as_list().is_some_and(|clause| {
        clause.len() >= 3
            && clause[0].as_list().is_some_and(|params| {
                params.is_empty()
                    || params
                        .iter()
                        .all(|p| p.as_list().is_some_and(|pp| pp.len() == 2))
            })
    })
}

fn format_special(items: &[Expr], indent: usize) -> Option<String> {
    let head = items.first()?.as_symbol()?;
    match head {
        "defn" | "defasync" | "defgen" if items.len() >= 3 => {
            let public = items.get(1).is_some_and(|item| item.is_symbol("pub"));
            let base = usize::from(public);
            if head != "defgen"
                && items.len() >= 3 + base
                && is_multi_arity_clause_fmt(&items[2 + base])
            {
                let prefix = if public {
                    format!("({} pub {}", head, items[2].flat())
                } else {
                    format!("({} {}", head, items[1].flat())
                };
                let mut output = prefix;
                for clause in &items[2 + base..] {
                    output.push('\n');
                    output.push_str(&"  ".repeat(indent + 1));
                    if let Some(clause_items) = clause.as_list()
                        && clause_items.len() >= 3
                    {
                        let cp = format!("({} {}", clause_items[0].flat(), clause_items[1].flat());
                        if cp.len() + (indent + 1) * 2 <= WIDTH {
                            output.push_str(&cp);
                            for body in &clause_items[2..] {
                                output.push('\n');
                                output.push_str(&"  ".repeat(indent + 2));
                                output.push_str(&format_expr(body, indent + 2));
                            }
                            output.push(')');
                            continue;
                        }
                    }
                    output.push_str(&format_expr(clause, indent + 1));
                }
                output.push(')');
                return Some(output);
            }
            let body_index = fn_header_body_start(head, items)?;
            let return_index = body_index - 1;
            let mut prefix = format!("({} {}", head, items[1].flat());
            for item in &items[2..=return_index] {
                prefix.push(' ');
                prefix.push_str(&item.flat());
            }
            if prefix.len() + indent * 2 <= WIDTH {
                let mut output = prefix;
                for body in &items[body_index..] {
                    output.push('\n');
                    output.push_str(&"  ".repeat(indent + 1));
                    output.push_str(&format_expr(body, indent + 1));
                }
                output.push(')');
                return Some(output);
            }
            None
        }
        // (defexport js|c name ((param Type) ...) ReturnType body ...)
        "defexport" if items.len() > 5 => {
            let mut prefix = format!("(defexport {} {}", items[1].flat(), items[2].flat());
            for item in &items[3..5] {
                prefix.push(' ');
                prefix.push_str(&item.flat());
            }
            if prefix.len() + indent * 2 <= WIDTH {
                let mut output = prefix;
                for body in &items[5..] {
                    output.push('\n');
                    output.push_str(&"  ".repeat(indent + 1));
                    output.push_str(&format_expr(body, indent + 1));
                }
                output.push(')');
                return Some(output);
            }
            None
        }
        "deftrait" if items.len() >= 3 => {
            let body_index = if items[1].is_symbol("pub") { 3 } else { 2 };
            if items.len() <= body_index {
                return None;
            }
            let prefix = if body_index == 3 {
                format!("(deftrait pub {}", items[2].flat())
            } else {
                format!("(deftrait {}", items[1].flat())
            };
            let mut output = prefix;
            for item in &items[body_index..] {
                output.push('\n');
                output.push_str(&"  ".repeat(indent + 1));
                output.push_str(&format_expr(item, indent + 1));
            }
            output.push(')');
            Some(output)
        }
        "impl" if items.len() > 4 && items[2].is_symbol("for") => {
            let prefix = format!("(impl {} for {}", items[1].flat(), items[3].flat());
            if prefix.len() + indent * 2 <= WIDTH {
                let mut output = prefix;
                for item in &items[4..] {
                    output.push('\n');
                    output.push_str(&"  ".repeat(indent + 1));
                    output.push_str(&format_expr(item, indent + 1));
                }
                output.push(')');
                return Some(output);
            }
            None
        }
        "defstruct" | "defenum" if items.len() >= 2 => {
            let public = items.get(1).is_some_and(|item| item.is_symbol("pub"));
            let body_index = if public && items.len() > 2 { 3 } else { 2 };
            let prefix = if public && items.len() > 2 {
                format!("({} pub {}", head, items[2].flat())
            } else {
                format!("({} {}", head, items[1].flat())
            };
            let mut output = prefix;
            for field in &items[body_index..] {
                output.push('\n');
                output.push_str(&"  ".repeat(indent + 1));
                if head == "defenum" {
                    output.push_str(&format_enum_variant(field, indent + 1));
                } else {
                    output.push_str(&format_expr(field, indent + 1));
                }
            }
            output.push(')');
            Some(output)
        }
        "deftest" | "cfg" if items.len() >= 2 => {
            let mut output = format!("({} {}", head, items[1].flat());
            for field in &items[2..] {
                output.push('\n');
                output.push_str(&"  ".repeat(indent + 1));
                output.push_str(&format_expr(field, indent + 1));
            }
            output.push(')');
            Some(output)
        }
        "cfg-if" if items.len() >= 2 => {
            let mut output = "(cfg-if".to_owned();
            for branch in &items[1..] {
                output.push('\n');
                output.push_str(&"  ".repeat(indent + 1));
                output.push_str(&format_expr(branch, indent + 1));
            }
            output.push(')');
            Some(output)
        }
        "defmacro" | "defsyntax" | "defproc" | "defconst" | "deftype"
            if items.len() == 3 || items.len() == 4 || items.len() == 5 =>
        {
            let public = items[1].is_symbol("pub");
            let body_index = if head == "deftype" {
                if public { 3 } else { 2 }
            } else if public {
                4
            } else {
                3
            };
            if items.len() != body_index + 1 {
                return None;
            }
            let mut prefix = format!("({} {}", head, items[1].flat());
            for item in &items[2..body_index] {
                prefix.push(' ');
                prefix.push_str(&item.flat());
            }
            if matches!(head, "defconst" | "deftype") {
                let body = format_expr(&items[body_index], indent + 1);
                if !body.contains('\n') && prefix.len() + 1 + body.len() + 1 + indent * 2 <= WIDTH {
                    return Some(format!("{} {})", prefix, body));
                }
            }
            if prefix.len() + indent * 2 <= WIDTH {
                let mut output = prefix;
                output.push('\n');
                output.push_str(&"  ".repeat(indent + 1));
                output.push_str(&format_expr(&items[body_index], indent + 1));
                output.push(')');
                return Some(output);
            }
            None
        }
        "if" if items.len() == 4 => {
            let condition = format_expr(&items[1], indent + 1);
            if !condition.contains('\n') {
                let mut output = format!("(if {}", condition);
                for branch in &items[2..] {
                    output.push('\n');
                    output.push_str(&"  ".repeat(indent + 1));
                    output.push_str(&format_expr(branch, indent + 1));
                }
                output.push(')');
                return Some(output);
            }
            None
        }
        "match" | "case" if items.len() >= 3 => {
            let scrutinee = format_expr(&items[1], indent + 1);
            if !scrutinee.contains('\n') {
                let mut output = format!("({} {}", head, scrutinee);
                for arm in &items[2..] {
                    output.push('\n');
                    output.push_str(&"  ".repeat(indent + 1));
                    output.push_str(&format_expr(arm, indent + 1));
                }
                output.push(')');
                return Some(output);
            }
            None
        }
        "while" | "unwind-protect" if items.len() >= 3 => {
            let condition = format_expr(&items[1], indent + 1);
            if !condition.contains('\n') {
                let mut output = format!("({} {}", head, condition);
                for body in &items[2..] {
                    output.push('\n');
                    output.push_str(&"  ".repeat(indent + 1));
                    output.push_str(&format_expr(body, indent + 1));
                }
                output.push(')');
                return Some(output);
            }
            None
        }
        "for" if items.len() >= 3 => {
            let spec = format_expr(&items[1], indent + 1);
            if !spec.contains('\n') {
                let mut output = format!("(for {}", spec);
                for body in &items[2..] {
                    output.push('\n');
                    output.push_str(&"  ".repeat(indent + 1));
                    output.push_str(&format_expr(body, indent + 1));
                }
                output.push(')');
                return Some(output);
            }
            None
        }
        "do" if items.len() > 2 => {
            let mut output = "(do".to_owned();
            for body in &items[1..] {
                output.push('\n');
                output.push_str(&"  ".repeat(indent + 1));
                output.push_str(&format_expr(body, indent + 1));
            }
            output.push(')');
            Some(output)
        }
        "let" | "let*" if items.len() >= 3 => {
            let bindings = format_expr(&items[1], indent + 1);
            if !bindings.contains('\n') {
                let mut output = format!("({} {}", head, bindings);
                for body in &items[2..] {
                    output.push('\n');
                    output.push_str(&"  ".repeat(indent + 1));
                    output.push_str(&format_expr(body, indent + 1));
                }
                output.push(')');
                return Some(output);
            }
            None
        }
        "define" if items.len() >= 4 && items[1].as_list().is_some() => {
            let prefix = format!("(define {} {}", items[1].flat(), items[2].flat());
            if prefix.len() + indent * 2 <= WIDTH {
                let mut output = prefix;
                for body in &items[3..] {
                    output.push('\n');
                    output.push_str(&"  ".repeat(indent + 1));
                    output.push_str(&format_expr(body, indent + 1));
                }
                output.push(')');
                return Some(output);
            }
            None
        }
        "letrec" if items.len() >= 3 => {
            let mut output = "(letrec (".to_owned();
            if let Some(binding_items) = items[1].as_list() {
                for (index, binding) in binding_items.iter().enumerate() {
                    if index > 0 {
                        output.push('\n');
                        output.push_str(&"  ".repeat(indent + 1));
                        output.push(' ');
                    }
                    output.push_str(&format_letrec_binding(binding, indent + 2));
                }
                output.push(')');
            } else {
                let bindings = format_expr(&items[1], indent + 1);
                if bindings.contains('\n') {
                    return None;
                }
                output = format!("(letrec {}", bindings);
            }
            for body in &items[2..] {
                output.push('\n');
                output.push_str(&"  ".repeat(indent + 1));
                output.push_str(&format_expr(body, indent + 1));
            }
            output.push(')');
            Some(output)
        }
        "quasiquote" if items.len() == 2 => {
            let inner = format_expr(&items[1], indent + 1);
            if !inner.contains('\n') {
                return Some(format!("(quasiquote {})", inner));
            }
            let mut output = "(quasiquote".to_owned();
            output.push('\n');
            output.push_str(&"  ".repeat(indent + 1));
            output.push_str(&inner);
            output.push(')');
            Some(output)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_source;
    use crate::source::SourceFile;

    #[test]
    fn formats_defn_canonically() {
        let source = SourceFile::new("x.lust", "(defn main () unit (println \"hello\"))");
        let parsed = parse_source(&source);
        assert_eq!(
            format_program(&parsed.expressions),
            "(defn main () unit\n  (println \"hello\"))\n"
        );
    }
    fn format_source(text: &str) -> String {
        let source = SourceFile::new("x.lust", text);
        let parsed = parse_source(&source);
        format_program_with_comments(&parsed.expressions, &parsed.comments, &source)
    }

    #[test]
    fn whole_line_comments_before_body_items_keep_special_shape() {
        let formatted = format_source(
            "(defn main () unit\n  ;; explain the step\n  (println \"one\")\n  (println \"two\"))\n",
        );
        assert_eq!(
            formatted,
            "(defn main () unit\n  ;; explain the step\n  (println \"one\")\n  (println \"two\"))\n"
        );
    }

    #[test]
    fn trailing_comments_attach_to_the_line_they_follow() {
        let formatted = format_source(
            "(defn main () unit\n  (println \"one\")  ;; first\n  (println \"two\"))\n",
        );
        assert_eq!(
            formatted,
            "(defn main () unit\n  (println \"one\")  ;; first\n  (println \"two\"))\n"
        );
    }

    #[test]
    fn final_gap_comments_push_the_closing_delimiter_down() {
        let formatted = format_source("(defstruct Point\n  (x f64)  ;; x coordinate\n)\n");
        assert_eq!(
            formatted,
            "(defstruct Point\n  (x f64)  ;; x coordinate\n  )\n"
        );
    }

    #[test]
    fn documented_bindings_keep_the_let_shape() {
        let formatted = format_source(
            "(defn main () unit\n  (let ((x i64 5)  ;; the binding\n        (y i64 10))\n    (println (+ x y))))\n",
        );
        assert_eq!(
            formatted,
            "(defn main () unit\n  (let ((x i64 5)  ;; the binding\n      (y i64 10))\n    (println (+ x y))))\n"
        );
    }

    #[test]
    fn comments_in_form_prefixes_preserve_special_body_layout() {
        let input = "(defn ;; bizarre\n  main () unit\n  (println \"one\")\n  (println \"two\"))\n";
        let formatted = format_source(input);
        assert_eq!(
            formatted,
            "(defn  ;; bizarre\n  main () unit\n  (println \"one\")\n  (println \"two\"))\n"
        );
        let twice = format_source(&formatted);
        assert_eq!(formatted, twice);

        let let_input = "(defn main () unit\n  (let ;; note\n    ((x i64 1))\n    (println x)\n    (println (+ x 1))))\n";
        let let_fmt = format_source(let_input);
        assert_eq!(
            let_fmt,
            "(defn main () unit\n  (let  ;; note\n    ((x i64 1))\n    (println x)\n    (println (+ x 1))))\n"
        );
        assert_eq!(let_fmt, format_source(&let_fmt));
    }

    #[test]
    fn comments_inside_nested_forms_force_multiline_outward() {
        let formatted = format_source("(defn main () unit\n  (println (+ x ;; why\n    y)))\n");
        assert!(formatted.contains(";; why"), "{formatted}");
        assert!(formatted.contains('y'), "{formatted}");
        // the println cannot stay flat because the interior comment breaks lines
        assert!(formatted.contains('\n'), "{formatted}");
    }

    #[test]
    fn formatting_with_comments_is_idempotent() {
        let once = format_source(
            "(defn main () unit\n  ;; entry\n  (let ((x i64 5)  ;; documented\n        (y i64 10))\n    (println (+ x y))  ;; trailing\n    ;; final\n    ))\n",
        );
        let twice = {
            let source = SourceFile::new("x.lust", once.clone());
            let parsed = parse_source(&source);
            format_program_with_comments(&parsed.expressions, &parsed.comments, &source)
        };
        assert_eq!(once, twice);
    }

    #[test]
    fn no_comment_is_lost_in_any_position() {
        let input =
            "(defn main () unit\n  ;; one\n  (println \"x\")  ;; two\n  ;; three\n  )\n;; footer\n";
        let formatted = format_source(input);
        for comment in [";; one", ";; two", ";; three", ";; footer"] {
            assert!(
                formatted.contains(comment),
                "missing {comment} in {formatted}"
            );
        }
    }

    #[test]
    fn preserves_top_level_and_trailing_comments() {
        let source = SourceFile::new(
            "x.lust",
            "; module docs\n(defn main () unit (println \"hello\")) ; trailing\n\n; footer\n",
        );
        let parsed = parse_source(&source);
        let formatted =
            format_program_with_comments(&parsed.expressions, &parsed.comments, &source);
        assert_eq!(
            formatted,
            "; module docs\n(defn main () unit\n  (println \"hello\"))  ; trailing\n\n; footer\n"
        );
    }

    #[test]
    fn formats_v5_forms_and_range_preserves_surrounding_bytes() {
        let src = "(defstruct pub Point (x f32) (y f32))\n\
(defenum pub Shape (Circle (radius f32) (segments usize) (filled bool) (stroke f32) (opacity f32) (z_index i32)) (Dot))\n\
(deftype pub Alias (Result i64 string))\n\
(defn foo ((x i64)) i64 (effects pure) (+ x 1))\n\
(letrec ((even? ((n i64)) bool (if (= n 0) true (odd? (- n 1)))) (odd? ((n i64)) bool (if (= n 0) false (even? (- n 1))))) (even? 4))\n";
        let sf = SourceFile::new("test.lust", src.to_owned());
        let parsed = parse_source(&sf);
        let once = format_program_with_comments(&parsed.expressions, &parsed.comments, &sf);
        let sf2 = SourceFile::new("test.lust", once.clone());
        let parsed2 = parse_source(&sf2);
        let twice = format_program_with_comments(&parsed2.expressions, &parsed2.comments, &sf2);
        assert_eq!(once, twice, "v5 formatting must be idempotent:\n{once}");
        assert!(once.contains("(defstruct pub Point\n"), "{once}");
        assert!(
            once.contains("(deftype pub Alias (Result i64 string))"),
            "{once}"
        );
        assert!(
            once.contains("(defn foo ((x i64)) i64 (effects pure)\n"),
            "{once}"
        );

        let messy = "(defn   a () unit   pass)\n\n(defn  b () unit   pass)\n";
        let msf = SourceFile::new("range.lust", messy.to_owned());
        let mp = parse_source(&msf);
        let ranged =
            format_range_with_comments(&mp.expressions, &mp.comments, &msf, 26, messy.len());
        assert!(
            ranged.starts_with("(defn   a () unit   pass)\n\n"),
            "{ranged}"
        );
        assert!(ranged.ends_with("(defn b () unit\n  pass)\n"), "{ranged}");
    }
}
