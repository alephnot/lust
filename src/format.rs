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
) -> Result<String, Span> {
    for comment in comments {
        if expressions.iter().any(|expression| {
            comment.span.start >= expression.span.start && comment.span.start < expression.span.end
        }) {
            return Err(comment.span);
        }
    }
    if comments.is_empty() {
        return Ok(format_program(expressions));
    }

    let mut consumed = vec![false; comments.len()];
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
            if consumed[index]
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
            consumed[index] = true;
        }

        let mut formatted_expression = format_expr(expression, 0);
        let expression_end_line = source.line_col(expression.span.end).0;
        for (index, comment) in comments.iter().enumerate() {
            if consumed[index]
                || comment.whole_line
                || comment.span.start < expression.span.end
                || comment.span.start >= next_start
            {
                continue;
            }
            if source.line_col(comment.span.start).0 == expression_end_line {
                formatted_expression.push_str("  ");
                formatted_expression.push_str(comment.text.trim_end());
                consumed[index] = true;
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
        .filter(|(index, _)| !consumed[*index])
        .map(|(_, comment)| comment.text.trim_end().to_owned())
        .collect::<Vec<_>>();
    if !remaining.is_empty() {
        chunks.push(remaining.join("\n"));
    }

    let mut output = chunks.join("\n\n");
    if !output.is_empty() {
        output.push('\n');
    }
    Ok(output)
}

fn format_special(items: &[Expr], indent: usize) -> Option<String> {
    let head = items.first()?.as_symbol()?;
    match head {
        "defn" if items.len() >= 5 => {
            let has_type_params = items
                .get(2)
                .and_then(Expr::as_list)
                .is_some_and(|parameters| {
                    !parameters.is_empty()
                        && parameters
                            .iter()
                            .all(|parameter| parameter.as_symbol().is_some())
                });
            let param_index = if has_type_params { 3 } else { 2 };
            let return_index = param_index + 1;
            let body_index = return_index + 1;
            if items.len() <= body_index {
                return None;
            }
            let mut prefix = format!("(defn {}", items[1].flat());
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
        "defstruct" if items.len() >= 2 => {
            let mut output = format!("(defstruct {}", items[1].flat());
            for field in &items[2..] {
                output.push('\n');
                output.push_str(&"  ".repeat(indent + 1));
                output.push_str(&format_expr(field, indent + 1));
            }
            output.push(')');
            Some(output)
        }
        "defenum" if items.len() >= 2 => {
            let mut output = format!("(defenum {}", items[1].flat());
            for variant in &items[2..] {
                output.push('\n');
                output.push_str(&"  ".repeat(indent + 1));
                output.push_str(&format_expr(variant, indent + 1));
            }
            output.push(')');
            Some(output)
        }
        "defmacro" if items.len() == 4 => {
            let prefix = format!("(defmacro {} {}", items[1].flat(), items[2].flat());
            if prefix.len() + indent * 2 <= WIDTH {
                let mut output = prefix;
                output.push('\n');
                output.push_str(&"  ".repeat(indent + 1));
                output.push_str(&format_expr(&items[3], indent + 1));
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
        "match" if items.len() >= 3 => {
            let scrutinee = format_expr(&items[1], indent + 1);
            if !scrutinee.contains('\n') {
                let mut output = format!("(match {}", scrutinee);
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
        "while" if items.len() >= 3 => {
            let condition = format_expr(&items[1], indent + 1);
            if !condition.contains('\n') {
                let mut output = format!("(while {}", condition);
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
        "let" if items.len() >= 3 => {
            let bindings = format_expr(&items[1], indent + 1);
            if !bindings.contains('\n') {
                let mut output = format!("(let {}", bindings);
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
        let source = SourceFile::new("x.pth", "(defn main () unit (println \"hello\"))");
        let parsed = parse_source(&source);
        assert_eq!(
            format_program(&parsed.expressions),
            "(defn main () unit\n  (println \"hello\"))\n"
        );
    }
    #[test]
    fn preserves_top_level_and_trailing_comments() {
        let source = SourceFile::new(
            "x.pth",
            "; module docs\n(defn main () unit (println \"hello\")) ; trailing\n\n; footer\n",
        );
        let parsed = parse_source(&source);
        let formatted =
            format_program_with_comments(&parsed.expressions, &parsed.comments, &source)
                .expect("top-level comments format");
        assert_eq!(
            formatted,
            "; module docs\n(defn main () unit\n  (println \"hello\"))  ; trailing\n\n; footer\n"
        );
    }

    #[test]
    fn rejects_comments_inside_forms() {
        let source = SourceFile::new("x.pth", "(defn main () unit\n  ; inside\n  pass)\n");
        let parsed = parse_source(&source);
        assert!(
            format_program_with_comments(&parsed.expressions, &parsed.comments, &source).is_err()
        );
    }
}
