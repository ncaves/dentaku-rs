//! Errors, mirroring the Ruby gem's exception classes
//! (`UnboundVariableError`, `ParseError`, `TokenizerError`, `ArgumentError`,
//! `ZeroDivisionError`, `MathDomainError`).

use std::fmt;

use crate::value::Value;

/// Reasons of `Dentaku::ParseError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseReason {
    NodeInvalid,
    TooFewOperands,
    TooManyOperands,
    UndefinedFunction,
    UnprocessedToken,
    UnknownCaseToken,
    UnbalancedBracket,
    UnbalancedParenthesis,
    UnknownGroupingToken,
    NotImplementedTokenCategory,
    InvalidStatement,
}

/// Reasons of `Dentaku::TokenizerError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenizerReason {
    ParseError,
    TooManyClosingParentheses,
    TooManyOpeningParentheses,
    UnexpectedZeroWidthMatch,
}

/// Reasons of `Dentaku::ArgumentError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgumentReason {
    IncompatibleType,
    InvalidOperator,
    InvalidValue,
    TooFewArguments,
    WrongNumberOfArguments,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ErrorKind {
    /// `Dentaku::UnboundVariableError`
    UnboundVariable(Vec<String>),
    /// `Dentaku::ParseError`
    Parse(ParseReason),
    /// `Dentaku::TokenizerError`
    Tokenizer(TokenizerReason),
    /// `Dentaku::ArgumentError`
    Argument(ArgumentReason),
    /// `Dentaku::ZeroDivisionError`
    ZeroDivision,
    /// `Dentaku::MathDomainError` (function name)
    MathDomain(String),
    /// `TSort::Cyclic` raised by the bulk solver
    Cyclic,
    /// Raised by user supplied functions via [`Error::custom`].
    Custom,
    /// A plain Ruby exception (`NoMethodError`, `TypeError`, ...) that the
    /// emulated dentaku version would not wrap in a `Dentaku::Error`
    /// (only produced by [`crate::Dialect::Dentaku35`]).
    Runtime(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    kind: ErrorKind,
    message: String,
    assigned_to: Option<String>,
}

pub(crate) type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Error {
            kind,
            message: message.into(),
            assigned_to: None,
        }
    }

    /// Error to return from custom functions.
    pub fn custom(message: impl Into<String>) -> Self {
        Error::new(ErrorKind::Custom, message)
    }

    pub fn kind(&self) -> &ErrorKind {
        &self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Name of the variable being solved when the error happened (bulk solver).
    pub fn assigned_to(&self) -> Option<&str> {
        self.assigned_to.as_deref()
    }

    pub fn is_unbound_variable(&self) -> bool {
        matches!(self.kind, ErrorKind::UnboundVariable(_))
    }

    /// Unbound variable names (empty for other kinds of errors).
    pub fn unbound_variables(&self) -> &[String] {
        match &self.kind {
            ErrorKind::UnboundVariable(v) => v,
            _ => &[],
        }
    }

    pub(crate) fn with_assigned_to(mut self, name: &str) -> Self {
        self.assigned_to = Some(name.to_string());
        self
    }

    pub(crate) fn unbound(vars: Vec<String>) -> Self {
        let vars = uniq(vars);
        let msg = format!("no value provided for variables: {}", vars.join(", "));
        Error::new(ErrorKind::UnboundVariable(vars), msg)
    }

    pub(crate) fn parse(reason: ParseReason, message: impl Into<String>) -> Self {
        Error::new(ErrorKind::Parse(reason), message)
    }

    pub(crate) fn invalid_statement() -> Self {
        Error::parse(ParseReason::InvalidStatement, "Invalid statement")
    }

    pub(crate) fn tokenizer(reason: TokenizerReason, message: impl Into<String>) -> Self {
        Error::new(ErrorKind::Tokenizer(reason), message)
    }

    pub(crate) fn argument(reason: ArgumentReason, message: impl Into<String>) -> Self {
        Error::new(ErrorKind::Argument(reason), message)
    }

    pub(crate) fn incompatible(message: impl Into<String>) -> Self {
        Error::argument(ArgumentReason::IncompatibleType, message)
    }

    pub(crate) fn invalid_value(message: impl Into<String>) -> Self {
        Error::argument(ArgumentReason::InvalidValue, message)
    }

    pub(crate) fn invalid_operator(operation: &str, operator: &str) -> Self {
        Error::argument(
            ArgumentReason::InvalidOperator,
            format!(
                "{} requires operands that respond to {}",
                operation, operator
            ),
        )
    }

    pub(crate) fn too_few_arguments(function: &str, actual: usize) -> Self {
        Error::argument(
            ArgumentReason::TooFewArguments,
            format!(
                "{}() has too few arguments (given {}, expected at least 1)",
                function, actual
            ),
        )
    }

    pub(crate) fn zero_division() -> Self {
        Error::new(ErrorKind::ZeroDivision, "divided by 0")
    }

    pub(crate) fn math_domain(function: &str, args: &[Value]) -> Self {
        let args: Vec<String> = args.iter().map(|a| a.inspect()).collect();
        Error::new(
            ErrorKind::MathDomain(function.to_string()),
            format!(
                "Numerical argument is out of domain - \"{}\" ({})",
                function,
                args.join(", ")
            ),
        )
    }

    pub(crate) fn too_many_digits() -> Self {
        Error::invalid_value(format!(
            "Number has more than {} digits",
            crate::num::MAX_DIGITS
        ))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

pub(crate) fn uniq(v: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::with_capacity(v.len());
    v.into_iter().filter(|s| seen.insert(s.clone())).collect()
}
