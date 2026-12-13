//! Canonical AlloyScript formatter (`alloyscript fmt`).
//!
//! Conservative by design: formatting never changes semantics.
//! Sub-expressions are parenthesized where precedence could otherwise
//! re-associate; blocks indent by four spaces. Idempotent:
//! `format(format(parse(x))) == format(parse(x))`.

use crate::{Expr, Pattern, Program, Stmt};

pub fn format_program(program: &Program) -> String {
    if program.stmts.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for stmt in &program.stmts {
        out.push_str(&format_stmt(stmt, 0));
        out.push('\n');
    }
    out
}

fn pad(indent: usize) -> String {
    "    ".repeat(indent)
}

fn format_block(stmts: &[Stmt], indent: usize) -> String {
    if stmts.is_empty() {
        return "{}".to_string();
    }
    let mut out = String::from("{\n");
    for stmt in stmts {
        out.push_str(&format_stmt(stmt, indent + 1));
        out.push('\n');
    }
    out.push_str(&pad(indent));
    out.push('}');
    out
}

fn format_stmt(stmt: &Stmt, indent: usize) -> String {
    let p = pad(indent);
    match stmt {
        Stmt::Let { name, value, .. } => format!("{}let {} = {};", p, name, format_expr(value, indent)),
        Stmt::LetDestructure {
            pattern, value, ..
        } => format!(
            "{}let {} = {};",
            p,
            format_pattern(pattern),
            format_expr(value, indent)
        ),
        Stmt::Loop { body, .. } => format!("{}loop {}", p, format_block(body, indent)),
        Stmt::Return { value: expr, .. } => format!("{}return {};", p, format_expr(expr, indent)),
        Stmt::Expr { value: expr, .. } => format!("{}{};", p, format_expr(expr, indent)),
        Stmt::Break { .. } => format!("{}break;", p),
        Stmt::Continue { .. } => format!("{}continue;", p),
        Stmt::Import { path, alias, .. } => match alias {
            Some(a) => format!("{}import {:?} as {};", p, path, a),
            None => format!("{}import {:?};", p, path),
        },
        Stmt::Try {
            body,
            catch_name,
            catch_body,
            ..
        } => format!(
            "{}try {} catch ({}) {}",
            p,
            format_block(body, indent),
            catch_name,
            format_block(catch_body, indent)
        ),
        Stmt::While { cond, body, .. } => format!(
            "{}while ({}) {}",
            p,
            format_expr(cond, indent),
            format_block(body, indent)
        ),
        Stmt::For {
            index_name,
            name,
            iterable,
            body,
            ..
        } => {
            let vars = match index_name {
                Some(index) => format!("{}, {}", index, name),
                None => name.clone(),
            };
            format!(
                "{}for ({} in {}) {}",
                p,
                vars,
                format_expr(iterable, indent),
                format_block(body, indent)
            )
        }
    }
}

fn format_operand(expr: &Expr, indent: usize) -> String {
    match expr {
        Expr::Infix(..) | Expr::Assign { .. } | Expr::Ternary { .. } => {
            format!("({})", format_expr(expr, indent))
        }
        other => format_expr(other, indent),
    }
}

fn format_pattern(pattern: &Pattern) -> String {
    match pattern {
        Pattern::Name(name) => name.clone(),
        Pattern::Literal(expr) => format_expr(expr, 0),
        Pattern::Array { items, rest } => {
            let mut parts: Vec<String> = items.iter().map(format_pattern).collect();
            if let Some(rest) = rest {
                parts.push(format!("...{}", rest));
            }
            format!("[{}]", parts.join(", "))
        }
        Pattern::Record { fields, rest } => {
            let mut parts: Vec<String> = fields
                .iter()
                .map(|(key, sub)| {
                    if let Pattern::Name(name) = sub {
                        if name == key {
                            return key.clone();
                        }
                    }
                    format!("{}: {}", key, format_pattern(sub))
                })
                .collect();
            if let Some(rest) = rest {
                parts.push(format!("...{}", rest));
            }
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn escape_literal(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str("\\$"),
            other => out.push(other),
        }
    }
}

fn quote_string(text: &str) -> String {
    let mut out = String::from("\"");
    escape_literal(text, &mut out);
    out.push('"');
    out
}

fn is_valid_ident(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn format_expr(expr: &Expr, indent: usize) -> String {
    match expr {
        Expr::Int(v) => v.to_string(),
        Expr::Float(v) => {
            if v.fract() == 0.0 && v.is_finite() {
                format!("{:.1}", v)
            } else {
                format!("{}", v)
            }
        }
        Expr::Record(entries) => {
            let parts: Vec<String> = entries
                .iter()
                .map(|(k, val)| {
                    let key = if is_valid_ident(k) {
                        k.clone()
                    } else {
                        quote_string(k)
                    };
                    // Shorthand when the value is the same-named ident.
                    if let Expr::Ident(name) = val {
                        if name == k && is_valid_ident(k) {
                            return k.clone();
                        }
                    }
                    format!("{}: {}", key, format_expr(val, indent))
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Expr::Str(s) => quote_string(s),
        Expr::Bool(v) => v.to_string(),
        Expr::Null => "null".to_string(),
        Expr::Spread(inner) => format!("...{}", format_expr(inner, indent)),
        Expr::Ternary { cond, then, els } => format!(
            "{} ? {} : {}",
            format_operand(cond, indent),
            format_expr(then, indent),
            format_expr(els, indent)
        ),
        Expr::CompoundAssign {
            target,
            op,
            value,
        } => format!(
            "{} {}= {}",
            format_expr(target, indent),
            op,
            format_expr(value, indent)
        ),
        Expr::MemberAssign {
            object,
            name,
            value,
        } => format!(
            "{}.{} = {}",
            format_expr(object, indent),
            name,
            format_expr(value, indent)
        ),
        Expr::Postfix { target, op } => {
            format!("{}{}", format_expr(target, indent), op)
        }
        Expr::DestructureAssign { pattern, value } => format!(
            "{} = {}",
            format_pattern(pattern),
            format_expr(value, indent)
        ),
        Expr::Match { scrutinee, arms } => {
            let rendered: Vec<String> = arms
                .iter()
                .map(|arm| {
                    let guard = match &arm.guard {
                        Some(g) => format!(" when {}", format_expr(g, indent)),
                        None => String::new(),
                    };
                    format!(
                        "{}{} => {}",
                        format_pattern(&arm.pattern),
                        guard,
                        format_expr(&arm.body, indent)
                    )
                })
                .collect();
            format!(
                "match ({}) {{ {} }}",
                format_expr(scrutinee, indent),
                rendered.join(", ")
            )
        }
        Expr::Ident(name) => name.clone(),
        Expr::Prefix(op, right) => format!("{}{}", op, format_operand(right, indent)),
        Expr::Infix(left, op, right) => format!(
            "{} {} {}",
            format_operand(left, indent),
            op,
            format_operand(right, indent)
        ),
        Expr::Assign { name, value } => format!("{} = {}", name, format_expr(value, indent)),
        Expr::IndexAssign {
            target,
            index,
            value,
        } => format!(
            "{}[{}] = {}",
            format_expr(target, indent),
            format_expr(index, indent),
            format_expr(value, indent)
        ),
        Expr::Range {
            start,
            end,
            inclusive,
        } => format!(
            "{}{}{}",
            format_expr(start, indent),
            if *inclusive { "..=" } else { ".." },
            format_expr(end, indent)
        ),
        Expr::Interpolated(parts) => {
            let mut out = String::from("\"");
            for part in parts {
                match part {
                    Expr::Str(lit) => escape_literal(lit, &mut out),
                    other => {
                        out.push_str("${");
                        out.push_str(&format_expr(other, indent));
                        out.push('}');
                    }
                }
            }
            out.push('"');
            out
        }
        Expr::If {
            cond,
            consequence,
            alternative,
        } => {
            let mut out = format!(
                "if ({}) {}",
                format_expr(cond, indent),
                format_block(consequence, indent)
            );
            if let Some(alt) = alternative {
                // Single nested-if alternative renders as `else if`.
                if alt.len() == 1 {
                    if let Stmt::Expr { value, .. } = &alt[0] {
                        if matches!(value, Expr::If { .. }) {
                            out.push_str(" else ");
                            out.push_str(&format_expr(value, indent));
                            return out;
                        }
                    }
                }
                out.push_str(" else ");
                out.push_str(&format_block(alt, indent));
            }
            out
        }
        Expr::Fn {
            params,
            defaults,
            variadic,
            body,
        } => {
            let mut parts: Vec<String> = params
                .iter()
                .enumerate()
                .map(|(i, name)| match defaults.get(i) {
                    Some(Some(default)) => {
                        format!("{} = {}", name, format_expr(default, indent))
                    }
                    _ => name.clone(),
                })
                .collect();
            if let Some(rest) = variadic {
                parts.push(format!("...{}", rest));
            }
            format!(
                "fn({}) {}",
                parts.join(", "),
                format_block(body, indent)
            )
        }
        Expr::Call { function, args } => {
            let rendered: Vec<String> = args.iter().map(|a| format_expr(a, indent)).collect();
            format!("{}({})", format_expr(function, indent), rendered.join(", "))
        }
        Expr::Array(elements) => {
            let rendered: Vec<String> =
                elements.iter().map(|e| format_expr(e, indent)).collect();
            format!("[{}]", rendered.join(", "))
        }
        Expr::Index { left, index } => format!(
            "{}[{}]",
            format_expr(left, indent),
            format_expr(index, indent)
        ),
        Expr::Member {
            object,
            name,
            optional,
        } => format!(
            "{}{}{}",
            format_expr(object, indent),
            if *optional { "?." } else { "." },
            name
        ),
    }
}
