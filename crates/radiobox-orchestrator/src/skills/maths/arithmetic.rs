use evalexpr::{eval_number, EvalexprError};
use thiserror::Error;

#[derive(Debug, Error, PartialEq)]
pub enum ArithmeticError {
    #[error("expression failed to parse: {0}")]
    ParseError(String),
    #[error("division by zero")]
    DivisionByZero,
    #[error("unsupported operation in expression (only + - * / and parentheses allowed)")]
    UnsupportedOperation,
    #[error("arithmetic overflow")]
    Overflow,
}

/// Allow-list: only digits, whitespace, decimal point, and `+ - * / ( )`.
fn is_allowed(expr: &str) -> bool {
    expr.chars()
        .all(|c| c.is_ascii_digit() || c.is_ascii_whitespace() || "+-*/().".contains(c))
}

/// Force float semantics by appending `.0` to any bare integer token.
/// Consumes the entire numeric literal (including any fractional part) as
/// one unit so that `1.5` is left untouched while `3` becomes `3.0`.
/// This prevents evalexpr from using integer division for expressions like
/// `(3/4)*250`.
fn as_float_expr(expr: &str) -> String {
    let bytes = expr.as_bytes();
    let mut out = String::with_capacity(expr.len() + 8);
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'.' {
                // consume the decimal point and fractional digits
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                out.push_str(&expr[start..i]);
            } else {
                out.push_str(&expr[start..i]);
                out.push_str(".0");
            }
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

pub fn evaluate_expression(expr: &str) -> Result<f64, ArithmeticError> {
    if !is_allowed(expr) {
        return Err(ArithmeticError::UnsupportedOperation);
    }

    let float_expr = as_float_expr(expr);
    let result = eval_number(&float_expr).map_err(|e| match e {
        EvalexprError::DivisionError { .. } => ArithmeticError::DivisionByZero,
        other => ArithmeticError::ParseError(other.to_string()),
    })?;

    if !result.is_finite() {
        if result.is_nan() || result.is_infinite() {
            return Err(ArithmeticError::DivisionByZero);
        }
        return Err(ArithmeticError::Overflow);
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eval_three_quarters_of_250_is_one_eighty_seven_point_five() {
        let result = evaluate_expression("(3/4)*250").unwrap();
        assert!((result - 187.5).abs() < 1e-9);
    }

    #[test]
    fn eval_operator_precedence() {
        let result = evaluate_expression("3+(4*5)").unwrap();
        assert!((result - 23.0).abs() < 1e-9);
    }

    #[test]
    fn eval_simple_addition() {
        let result = evaluate_expression("7 + 8").unwrap();
        assert!((result - 15.0).abs() < 1e-9);
    }

    #[test]
    fn eval_division_by_zero_is_typed_error() {
        assert_eq!(
            evaluate_expression("5/0"),
            Err(ArithmeticError::DivisionByZero)
        );
    }

    #[test]
    fn eval_sqrt_rejected() {
        assert_eq!(
            evaluate_expression("sqrt(144)"),
            Err(ArithmeticError::UnsupportedOperation)
        );
    }

    #[test]
    fn eval_caret_rejected() {
        assert_eq!(
            evaluate_expression("2^10"),
            Err(ArithmeticError::UnsupportedOperation)
        );
    }

    #[test]
    fn eval_modulo_rejected() {
        assert_eq!(
            evaluate_expression("10%3"),
            Err(ArithmeticError::UnsupportedOperation)
        );
    }

    #[test]
    fn eval_malformed_is_parse_error() {
        assert!(matches!(
            evaluate_expression("(3+"),
            Err(ArithmeticError::ParseError(_))
        ));
    }

    #[test]
    fn eval_decimals_allowed() {
        let result = evaluate_expression("1.5 * 2.0").unwrap();
        assert!((result - 3.0).abs() < 1e-9);
    }

    #[test]
    fn eval_negative_numbers() {
        let result = evaluate_expression("-3 + 5").unwrap();
        assert!((result - 2.0).abs() < 1e-9);
    }

    #[test]
    fn eval_a_third_of_500_via_fraction_form() {
        // Parser emits "(1/3)*500" for "a third of 500"; the float
        // preprocessor must coerce both integer literals so the division
        // produces 0.333… not integer 0.
        let result = evaluate_expression("(1/3)*500").unwrap();
        assert!((result - 166.6666666666).abs() < 1e-3, "got {result}");
    }
}
