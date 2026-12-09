//! AST nodes (`Dentaku::AST::*`): evaluation, dependency analysis and the
//! parse-time type validation the Ruby constructors perform.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::Arc;

use indexmap::IndexMap;
use num_bigint::BigInt;
use num_traits::{Signed, ToPrimitive, Zero};

use crate::datetime;
use crate::error::{uniq, Error, ParseReason, Result};
use crate::functions::{self, FunctionDef};
use crate::num::{self, BinOp, Num};
use crate::value::Value;

/// Static type of a node (`node.type` in Ruby), used for parse-time validation
/// and as the declared return type of custom functions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Numeric,
    Integer,
    String,
    Logical,
    DateTime,
    Duration,
    Array,
    List,
    Other(String),
}

impl Type {
    fn ruby_name(t: &Option<Type>) -> String {
        match t {
            None => String::new(),
            Some(Type::Numeric) => "numeric".into(),
            Some(Type::Integer) => "integer".into(),
            Some(Type::String) => "string".into(),
            Some(Type::Logical) => "logical".into(),
            Some(Type::DateTime) => "datetime".into(),
            Some(Type::Duration) => "duration".into(),
            Some(Type::Array) => "array".into(),
            Some(Type::List) => "list".into(),
            Some(Type::Other(s)) => s.clone(),
        }
    }
}

/// A value bound in the calculator memory: a plain value or a stored formula.
#[derive(Clone, Debug)]
pub enum Entry {
    Value(Value),
    Formula(Arc<Node>),
}

/// Evaluation context: a chain of variable maps (innermost first).
pub(crate) struct Scope<'a> {
    vars: &'a IndexMap<String, Entry>,
    parent: Option<&'a Scope<'a>>,
    /// `__evaluation_mode == :strict`
    pub strict: bool,
    /// `__static_dependencies`: never evaluate, report every branch
    pub static_mode: bool,
    /// evaluate with dentaku 3.5 semantics
    pub v35: bool,
}

impl<'a> Scope<'a> {
    pub fn new(vars: &'a IndexMap<String, Entry>, strict: bool) -> Self {
        Scope {
            vars,
            parent: None,
            strict,
            static_mode: false,
            v35: false,
        }
    }

    pub fn with_v35(mut self, v35: bool) -> Self {
        self.v35 = v35;
        self
    }

    pub fn new_static(vars: &'a IndexMap<String, Entry>) -> Self {
        Scope {
            vars,
            parent: None,
            strict: false,
            static_mode: true,
            v35: false,
        }
    }

    pub fn child<'b>(&'b self, vars: &'b IndexMap<String, Entry>) -> Scope<'b> {
        Scope {
            vars,
            parent: Some(self),
            strict: self.strict,
            static_mode: self.static_mode,
            v35: self.v35,
        }
    }

    pub fn get(&self, key: &str) -> Option<&'a Entry> {
        match self.vars.get(key) {
            Some(e) => Some(e),
            None => self.parent.and_then(|p| p.get(key)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiteralKind {
    Numeric,
    Logical,
    String,
    DateTime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArithOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
}

impl ArithOp {
    fn symbol(self) -> &'static str {
        match self {
            ArithOp::Add => "+",
            ArithOp::Sub => "-",
            ArithOp::Mul => "*",
            ArithOp::Div => "/",
            ArithOp::Mod => "%",
            ArithOp::Pow => "**",
        }
    }

    pub(crate) fn class_name(self) -> &'static str {
        match self {
            ArithOp::Add => "Dentaku::AST::Addition",
            ArithOp::Sub => "Dentaku::AST::Subtraction",
            ArithOp::Mul => "Dentaku::AST::Multiplication",
            ArithOp::Div => "Dentaku::AST::Division",
            ArithOp::Mod => "Dentaku::AST::Modulo",
            ArithOp::Pow => "Dentaku::AST::Exponentiation",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitOp {
    Or,
    And,
    ShiftLeft,
    ShiftRight,
}

impl BitOp {
    fn class_name(self) -> &'static str {
        match self {
            BitOp::Or => "Dentaku::AST::BitwiseOr",
            BitOp::And => "Dentaku::AST::BitwiseAnd",
            BitOp::ShiftLeft => "Dentaku::AST::BitwiseShiftLeft",
            BitOp::ShiftRight => "Dentaku::AST::BitwiseShiftRight",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    Lt,
    Gt,
    Le,
    Ge,
    Ne,
    Eq,
}

impl CmpOp {
    fn symbol(self) -> &'static str {
        match self {
            CmpOp::Lt => "<",
            CmpOp::Gt => ">",
            CmpOp::Le => "<=",
            CmpOp::Ge => ">=",
            CmpOp::Ne => "!=",
            CmpOp::Eq => "==",
        }
    }

    fn class_name(self) -> &'static str {
        match self {
            CmpOp::Lt => "Dentaku::AST::LessThan",
            CmpOp::Gt => "Dentaku::AST::GreaterThan",
            CmpOp::Le => "Dentaku::AST::LessThanOrEqual",
            CmpOp::Ge => "Dentaku::AST::GreaterThanOrEqual",
            CmpOp::Ne => "Dentaku::AST::NotEqual",
            CmpOp::Eq => "Dentaku::AST::Equal",
        }
    }
}

/// A parsed formula.
#[derive(Clone, Debug)]
pub enum Node {
    Nil,
    Literal {
        value: Value,
        kind: LiteralKind,
    },
    Identifier(String),
    Arithmetic {
        op: ArithOp,
        left: Box<Node>,
        right: Box<Node>,
    },
    Percentage(Box<Node>),
    Negation(Box<Node>),
    Bitwise {
        op: BitOp,
        left: Box<Node>,
        right: Box<Node>,
    },
    Comparator {
        op: CmpOp,
        left: Box<Node>,
        right: Box<Node>,
    },
    And(Box<Node>, Box<Node>),
    Or(Box<Node>, Box<Node>),
    Xor(Box<Node>, Box<Node>),
    Not(Box<Node>),
    Access(Box<Node>, Box<Node>),
    MemberAccess {
        structure: Box<Node>,
        member: String,
        case_sensitive: bool,
    },
    Array(Vec<Node>),
    Case {
        switch: Box<Node>,
        conditions: Vec<(Node, Node)>,
        else_branch: Option<Box<Node>>,
    },
    CaseSwitchVariable(Box<Node>),
    CaseWhen(Box<Node>),
    CaseThen(Box<Node>),
    CaseElse(Box<Node>),
    CaseConditional(Box<Node>, Box<Node>),
    Function {
        def: Arc<FunctionDef>,
        args: Vec<Node>,
    },
}

fn node_invalid(message: String) -> Error {
    Error::parse(ParseReason::NodeInvalid, message)
}

impl Node {
    // ----------------------------------------------------------------- types

    pub(crate) fn node_type(&self) -> Option<Type> {
        match self {
            Node::Literal { kind, .. } => Some(match kind {
                LiteralKind::Numeric => Type::Numeric,
                LiteralKind::Logical => Type::Logical,
                LiteralKind::String => Type::String,
                LiteralKind::DateTime => Type::DateTime,
            }),
            Node::Arithmetic { .. } | Node::Percentage(_) | Node::Negation(_) => {
                Some(Type::Numeric)
            }
            Node::Comparator { .. }
            | Node::And(..)
            | Node::Or(..)
            | Node::Xor(..)
            | Node::Not(_) => Some(Type::Logical),
            Node::Function { def, args } => functions::node_type(def, args),
            _ => None,
        }
    }

    pub(crate) fn is_pure(&self) -> bool {
        match self {
            Node::Nil | Node::Literal { .. } | Node::Identifier(_) => true,
            Node::Arithmetic { left, right, .. }
            | Node::Bitwise { left, right, .. }
            | Node::Comparator { left, right, .. }
            | Node::And(left, right)
            | Node::Or(left, right)
            | Node::Xor(left, right)
            | Node::Access(left, right)
            | Node::CaseConditional(left, right) => left.is_pure() && right.is_pure(),
            Node::Percentage(n)
            | Node::Negation(n)
            | Node::Not(n)
            | Node::CaseSwitchVariable(n)
            | Node::CaseWhen(n)
            | Node::CaseThen(n)
            | Node::CaseElse(n) => n.is_pure(),
            Node::MemberAccess { structure, .. } => structure.is_pure(),
            Node::Array(items) => items.iter().all(Node::is_pure),
            Node::Case {
                switch,
                conditions,
                else_branch,
            } => {
                switch.is_pure()
                    && conditions.iter().all(|(w, t)| w.is_pure() && t.is_pure())
                    && else_branch.as_ref().map_or(true, |e| e.is_pure())
            }
            Node::Function { def, args } => !def.volatile && args.iter().all(Node::is_pure),
        }
    }

    // ---------------------------------------------------------- constructors

    /// `node.dependencies.any?` at parse time: static in 4.x, a plain
    /// (evaluating) dependency check with an empty context in 3.5.
    fn has_dependencies(n: &Node, v35: bool) -> bool {
        if v35 {
            let empty = IndexMap::new();
            !n.dependencies(&Scope::new(&empty, false).with_v35(true))
                .is_empty()
        } else {
            !n.static_dependencies().is_empty()
        }
    }

    fn valid_arith_operand(n: &Node, v35: bool) -> bool {
        // type first: it is cheap, the static dependency walk is not
        matches!(
            n.node_type(),
            None | Some(Type::Numeric) | Some(Type::Integer) | Some(Type::Array)
        ) || Node::has_dependencies(n, v35)
    }

    fn valid_logical_operand(n: &Node, v35: bool) -> bool {
        n.node_type() == Some(Type::Logical) || Node::has_dependencies(n, v35)
    }

    pub(crate) fn arithmetic(op: ArithOp, left: Node, right: Node, v35: bool) -> Result<Node> {
        if !(Node::valid_arith_operand(&left, v35) || left.node_type() == Some(Type::DateTime)) {
            return Err(node_invalid(format!(
                "{} requires operands that are numeric or compatible types, not {}",
                op.class_name(),
                Type::ruby_name(&left.node_type())
            )));
        }
        let rt = right.node_type();
        if !(Node::valid_arith_operand(&right, v35)
            || rt == Some(Type::Duration)
            || rt == Some(Type::DateTime))
        {
            return Err(node_invalid(format!(
                "{} requires operands that are numeric or compatible types, not {}",
                op.class_name(),
                Type::ruby_name(&rt)
            )));
        }
        Ok(Node::Arithmetic {
            op,
            left: Box::new(left),
            right: Box::new(right),
        })
    }

    pub(crate) fn percentage(child: Node, v35: bool) -> Result<Node> {
        if !(Node::valid_arith_operand(&child, v35) || child.node_type() == Some(Type::DateTime)) {
            return Err(node_invalid(
                "Dentaku::AST::Percentage requires a numeric operand".into(),
            ));
        }
        Ok(Node::Percentage(Box::new(child)))
    }

    pub(crate) fn negation(child: Node, v35: bool) -> Result<Node> {
        if !(child.node_type() == Some(Type::Numeric) || Node::has_dependencies(&child, v35)) {
            return Err(node_invalid(
                "Dentaku::AST::Negation requires numeric operands".into(),
            ));
        }
        Ok(Node::Negation(Box::new(child)))
    }

    pub(crate) fn not(child: Node, v35: bool) -> Result<Node> {
        if !Node::valid_logical_operand(&child, v35) {
            return Err(node_invalid(
                "Dentaku::AST::Not requires a logical operand".into(),
            ));
        }
        Ok(Node::Not(Box::new(child)))
    }

    pub(crate) fn combinator(kind: &str, left: Node, right: Node, v35: bool) -> Result<Node> {
        let class = match kind {
            "and" => "Dentaku::AST::And",
            "or" => "Dentaku::AST::Or",
            _ => "Dentaku::AST::ExclusiveOr",
        };
        if !Node::valid_logical_operand(&left, v35) || !Node::valid_logical_operand(&right, v35) {
            return Err(node_invalid(format!("{} requires logical operands", class)));
        }
        let (l, r) = (Box::new(left), Box::new(right));
        Ok(match kind {
            "and" => Node::And(l, r),
            "or" => Node::Or(l, r),
            _ => Node::Xor(l, r),
        })
    }

    pub(crate) fn case(mut nodes: Vec<Node>) -> Result<Node> {
        if nodes.is_empty() {
            return Err(node_invalid("Case missing switch variable".into()));
        }
        let switch = match nodes.remove(0) {
            Node::CaseSwitchVariable(n) => n,
            _ => return Err(node_invalid("Case missing switch variable".into())),
        };
        let else_branch = match nodes.last() {
            Some(Node::CaseElse(_)) => match nodes.pop() {
                Some(Node::CaseElse(e)) => Some(e),
                _ => None,
            },
            _ => None,
        };
        let mut conditions = Vec::with_capacity(nodes.len());
        for n in nodes {
            match n {
                Node::CaseConditional(w, t) => {
                    let w = match *w {
                        Node::CaseWhen(inner) => *inner,
                        other => other,
                    };
                    let t = match *t {
                        Node::CaseThen(inner) => *inner,
                        other => other,
                    };
                    conditions.push((w, t));
                }
                _ => return Err(node_invalid("Node is not a CaseConditional".into())),
            }
        }
        Ok(Node::Case {
            switch,
            conditions,
            else_branch,
        })
    }

    pub(crate) fn case_conditional(when: Node, then: Node) -> Result<Node> {
        if !matches!(when, Node::CaseWhen(_)) {
            return Err(node_invalid(
                "Expected first argument to be a CaseWhen".into(),
            ));
        }
        if !matches!(then, Node::CaseThen(_)) {
            return Err(node_invalid(
                "Expected second argument to be a CaseThen".into(),
            ));
        }
        Ok(Node::CaseConditional(Box::new(when), Box::new(then)))
    }

    // ---------------------------------------------------------- dependencies

    pub(crate) fn static_dependencies(&self) -> Vec<String> {
        let empty = IndexMap::new();
        let scope = Scope::new_static(&empty);
        self.dependencies(&scope)
    }

    pub(crate) fn dependencies(&self, scope: &Scope<'_>) -> Vec<String> {
        match self {
            Node::Nil | Node::Literal { .. } => vec![],
            Node::Identifier(name) => match scope.get(name) {
                Some(Entry::Formula(n)) => n.dependencies(scope),
                Some(Entry::Value(_)) => vec![],
                None => vec![name.clone()],
            },
            Node::Arithmetic { .. }
            | Node::Bitwise { .. }
            | Node::Comparator { .. }
            | Node::Xor(..) => {
                // `(left.dependencies + right.dependencies).uniq` at every level;
                // collected in one pass so long chains (`a + b + ... + z`) stay linear
                let mut out = Vec::new();
                let mut seen = HashSet::new();
                self.collect_binary_dependencies(scope, &mut out, &mut seen);
                out
            }
            Node::And(left, right) | Node::Or(left, right) if scope.v35 => {
                // 3.5: plain union, no short-circuit analysis
                let mut d = left.dependencies(scope);
                d.extend(right.dependencies(scope));
                uniq(d)
            }
            Node::And(left, right) => combinator_dependencies(true, left, right, scope),
            Node::Or(left, right) => combinator_dependencies(false, left, right, scope),
            Node::Percentage(n)
            | Node::Negation(n)
            | Node::Not(n)
            | Node::CaseSwitchVariable(n)
            | Node::CaseWhen(n)
            | Node::CaseThen(n)
            | Node::CaseElse(n) => n.dependencies(scope),
            Node::Access(s, i) | Node::CaseConditional(s, i) => {
                let mut d = s.dependencies(scope);
                d.extend(i.dependencies(scope));
                d
            }
            Node::MemberAccess { structure, .. } => structure.dependencies(scope),
            Node::Array(items) => items.iter().flat_map(|n| n.dependencies(scope)).collect(),
            Node::Case {
                switch,
                conditions,
                else_branch,
            } => case_dependencies(switch, conditions, else_branch.as_deref(), self, scope),
            Node::Function { def, args } => functions::dependencies(def, args, scope),
        }
    }

    /// Dependencies of nested binary operations, de-duplicated in order of
    /// first appearance (same result as Ruby's `uniq` at each level).
    fn collect_binary_dependencies(
        &self,
        scope: &Scope<'_>,
        out: &mut Vec<String>,
        seen: &mut HashSet<String>,
    ) {
        // iterative over the left spine: long chains are left-deep
        let mut spine: Vec<&Node> = Vec::new();
        let mut node = self;
        loop {
            match node {
                Node::Arithmetic { left, right, .. }
                | Node::Bitwise { left, right, .. }
                | Node::Comparator { left, right, .. }
                | Node::Xor(left, right) => {
                    spine.push(right);
                    node = left;
                }
                leaf => {
                    spine.push(leaf);
                    break;
                }
            }
        }
        for n in spine.into_iter().rev() {
            match n {
                Node::Arithmetic { .. }
                | Node::Bitwise { .. }
                | Node::Comparator { .. }
                | Node::Xor(..) => n.collect_binary_dependencies(scope, out, seen),
                other => {
                    for d in other.dependencies(scope) {
                        if seen.insert(d.clone()) {
                            out.push(d);
                        }
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ evaluation

    pub(crate) fn value(&self, scope: &Scope<'_>) -> Result<Value> {
        match self {
            Node::Nil => Ok(Value::Nil),
            Node::Literal { value, .. } => Ok(value.clone()),
            Node::Identifier(name) => match scope.get(name) {
                None => Err(Error::unbound(vec![name.clone()])),
                Some(Entry::Value(v)) => Ok(v.clone()),
                Some(Entry::Formula(n)) => n.value(scope),
            },
            Node::Arithmetic { op, left, right } => eval_arithmetic(*op, left, right, scope),
            Node::Percentage(n) if scope.v35 => crate::compat35::percentage(&n.value(scope)?),
            Node::Negation(n) if scope.v35 => crate::compat35::negation(&n.value(scope)?),
            Node::Percentage(n) => {
                let v = arith_cast(&n.value(scope)?, "%", "Dentaku::AST::Percentage")?;
                simple_mul(&v, &Value::Float(0.01))
            }
            Node::Negation(n) => {
                let v = arith_cast(&n.value(scope)?, "*", "Dentaku::AST::Negation")?;
                simple_mul(&v, &Value::from(-1))
            }
            Node::Bitwise { op, left, right } => {
                eval_bitwise(*op, left.value(scope)?, right.value(scope)?)
            }
            Node::Comparator { op, left, right } => {
                eval_comparator(*op, left.value(scope)?, right.value(scope)?, scope.v35)
            }
            Node::And(l, r) if scope.v35 => {
                let v = l.value(scope)?;
                if v.truthy() {
                    r.value(scope)
                } else {
                    Ok(v)
                }
            }
            Node::Or(l, r) if scope.v35 => {
                let v = l.value(scope)?;
                if v.truthy() {
                    Ok(v)
                } else {
                    r.value(scope)
                }
            }
            Node::And(l, r) => eval_combinator(true, l, r, scope),
            Node::Or(l, r) => eval_combinator(false, l, r, scope),
            Node::Xor(l, r) => {
                let a = xor_operand(l.value(scope)?)?;
                let b = xor_operand(r.value(scope)?)?;
                Ok(Value::Bool(a ^ b))
            }
            Node::Not(n) => Ok(Value::Bool(!n.value(scope)?.truthy())),
            Node::Access(s, i) if scope.v35 => {
                // 3.5: `structure[index]`, no nil-safety
                let structure = s.value(scope)?;
                let index = i.value(scope)?;
                access_read_v35(&structure, &index)
            }
            Node::Access(s, i) => {
                let structure = s.value(scope)?;
                if structure.is_nil() {
                    return Ok(Value::Nil);
                }
                access_read(&structure, &i.value(scope)?)
            }
            Node::MemberAccess {
                structure,
                member,
                case_sensitive,
            } => {
                let s = structure.value(scope)?;
                if s.is_nil() {
                    return Ok(Value::Nil);
                }
                member_read(&s, member, *case_sensitive)
            }
            Node::Array(items) => Ok(Value::Array(
                items
                    .iter()
                    .map(|n| n.value(scope))
                    .collect::<Result<Vec<_>>>()?,
            )),
            Node::Case {
                switch,
                conditions,
                else_branch,
            } => {
                let switch_value = switch.value(scope)?;
                for (w, t) in conditions {
                    if w.value(scope)?.ruby_eq(&switch_value) {
                        return t.value(scope);
                    }
                }
                match else_branch {
                    Some(e) => e.value(scope),
                    None => Err(Error::invalid_value(format!(
                        "No block matched the switch value '{}'",
                        switch_value.to_ruby_s()
                    ))),
                }
            }
            Node::CaseSwitchVariable(n)
            | Node::CaseWhen(n)
            | Node::CaseThen(n)
            | Node::CaseElse(n) => n.value(scope),
            Node::CaseConditional(..) => Err(Error::invalid_statement()),
            Node::Function { def, args } => functions::call(def, args, scope),
        }
    }
}

fn combinator_dependencies(
    is_and: bool,
    left: &Node,
    right: &Node,
    scope: &Scope<'_>,
) -> Vec<String> {
    let ld = left.dependencies(scope);
    let rd = right.dependencies(scope);
    let all = || {
        let mut d = ld.clone();
        d.extend(rd.iter().cloned());
        uniq(d)
    };
    if scope.static_mode {
        return all();
    }
    if ld.is_empty() && left.is_pure() {
        match left.value(scope) {
            Ok(v) if decisive(is_and, &v) => return vec![],
            Ok(_) => {}
            Err(_) => return all(),
        }
    }
    if rd.is_empty() && right.is_pure() {
        match right.value(scope) {
            Ok(v) if decisive(is_and, &v) => return vec![],
            Ok(_) => {}
            Err(_) => return all(),
        }
    }
    all()
}

fn case_dependencies(
    switch: &Node,
    conditions: &[(Node, Node)],
    else_branch: Option<&Node>,
    _node: &Node,
    scope: &Scope<'_>,
) -> Vec<String> {
    let else_deps = || else_branch.map_or_else(Vec::new, |e| e.dependencies(scope));
    let all = || {
        let mut d = switch.dependencies(scope);
        for (w, t) in conditions {
            d.extend(w.dependencies(scope));
            d.extend(t.dependencies(scope));
        }
        d.extend(else_deps());
        d
    };
    let prunable = !scope.v35 && switch.is_pure() && conditions.iter().all(|(w, _)| w.is_pure());
    if scope.static_mode || !prunable {
        return all();
    }
    let switch_value = match switch.value(scope) {
        Ok(v) => v,
        Err(_) => return all(),
    };
    for (w, t) in conditions {
        match w.value(scope) {
            Ok(v) if v.ruby_eq(&switch_value) => return t.dependencies(scope),
            Ok(_) => {}
            Err(_) => return all(),
        }
    }
    else_deps()
}

/// Whether a single operand value already decides AND (falsy) / OR (truthy).
fn decisive(is_and: bool, v: &Value) -> bool {
    if is_and {
        !v.truthy()
    } else {
        v.truthy()
    }
}

fn eval_combinator(is_and: bool, left: &Node, right: &Node, scope: &Scope<'_>) -> Result<Value> {
    match left.value(scope) {
        Ok(v) => {
            if decisive(is_and, &v) {
                Ok(v)
            } else {
                right.value(scope)
            }
        }
        Err(e) if e.is_unbound_variable() => {
            // the left operand is unbound; the right operand may still decide
            let rv = right.value(scope)?;
            if decisive(is_and, &rv) {
                Ok(rv)
            } else {
                Err(e)
            }
        }
        Err(e) => Err(e),
    }
}

fn xor_operand(v: Value) -> Result<bool> {
    match v {
        Value::Bool(b) => Ok(b),
        Value::Nil => Ok(false),
        _ => Err(Error::incompatible(
            "Dentaku::AST::ExclusiveOr requires logical operands",
        )),
    }
}

// ------------------------------------------------------------------ arithmetic

/// Whether a (non string) value responds to the given arithmetic operator.
fn responds_to_arith(v: &Value, op: &str) -> bool {
    match v {
        Value::Integer(_) | Value::Float(_) | Value::Decimal(_) => true,
        Value::Array(_) => matches!(op, "+" | "-" | "*"),
        Value::Date(_) | Value::DateTime(_) => matches!(op, "+" | "-"),
        _ => false,
    }
}

/// `Arithmetic#cast`: numeric strings become numbers; values that do not
/// respond to the operator are rejected.
fn arith_cast(v: &Value, op: &str, class: &str) -> Result<Value> {
    match v {
        Value::String(s) => match num::parse_string(s) {
            Some(n) => {
                num::check_limits(&n)?;
                Ok(n)
            }
            None => Err(Error::invalid_value(format!(
                "String input '{}' is not coercible to numeric",
                s
            ))),
        },
        other => {
            if !responds_to_arith(other, op) {
                return Err(Error::invalid_operator(class, op));
            }
            if other.is_numeric() {
                num::check_limits(other)?;
            }
            Ok(other.clone())
        }
    }
}

fn simple_mul(a: &Value, b: &Value) -> Result<Value> {
    match (Num::of(a), Num::of(b)) {
        (Some(x), Some(y)) => Ok(num::arith(BinOp::Mul, &x, &y)?.into_value()),
        _ => Err(Error::incompatible(format!(
            "{} can't be coerced into {}",
            b.ruby_class(),
            a.ruby_class()
        ))),
    }
}

/// `Arithmetic#decimal`: BigDecimal(val.to_s)
fn to_decimal_value(v: &Value) -> Result<crate::decimal::Decimal> {
    match Num::of(v) {
        Some(n) => n.to_decimal(),
        None => Err(Error::incompatible(format!(
            "{} is not compatible with BigDecimal",
            v.ruby_class()
        ))),
    }
}

fn eval_arithmetic_v35(op: ArithOp, left: &Node, right: &Node, scope: &Scope<'_>) -> Result<Value> {
    use crate::compat35 as c;
    let class = op.class_name();
    let sym = op.symbol();
    match op {
        ArithOp::Div | ArithOp::Mod => {
            let rv = right.value(scope)?;
            let lv = left.value(scope)?;
            c::div_or_mod(op == ArithOp::Div, &lv, &rv, class)
        }
        _ => {
            let lv = left.value(scope)?;
            let rv = right.value(scope)?;
            if matches!(op, ArithOp::Add | ArithOp::Sub)
                && (left.node_type() == Some(Type::DateTime) || datetime::is_datetime(&lv))
            {
                return if op == ArithOp::Add {
                    datetime::date_add(&lv, &rv)
                } else {
                    datetime::date_sub(&lv, &rv)
                };
            }
            let l = c::cast(&lv, sym, class)?;
            let r = c::cast(&rv, sym, class)?;
            match op {
                ArithOp::Add => c::arith(BinOp::Add, &l, &r),
                ArithOp::Sub => c::arith(BinOp::Sub, &l, &r),
                ArithOp::Mul => c::arith(BinOp::Mul, &l, &r),
                _ => c::pow(&l, &r),
            }
        }
    }
}

fn eval_arithmetic(op: ArithOp, left: &Node, right: &Node, scope: &Scope<'_>) -> Result<Value> {
    if scope.v35 {
        return eval_arithmetic_v35(op, left, right, scope);
    }
    let class = op.class_name();
    match op {
        ArithOp::Add | ArithOp::Sub => {
            let lv = left.value(scope)?;
            let rv = right.value(scope)?;
            if left.node_type() == Some(Type::DateTime) || datetime::is_datetime(&lv) {
                return if op == ArithOp::Add {
                    datetime::date_add(&lv, &rv)
                } else {
                    datetime::date_sub(&lv, &rv)
                };
            }
            calculate(op, &lv, &rv)
        }
        ArithOp::Mul | ArithOp::Pow => {
            let lv = left.value(scope)?;
            let rv = right.value(scope)?;
            calculate(op, &lv, &rv)
        }
        ArithOp::Div | ArithOp::Mod => {
            let sym = op.symbol();
            let r = to_decimal_value(&arith_cast(&right.value(scope)?, sym, class)?)?;
            if r.is_zero() {
                return Err(Error::zero_division());
            }
            let l = to_decimal_value(&arith_cast(&left.value(scope)?, sym, class)?)?;
            let result = if op == ArithOp::Div {
                l.ruby_div(&r)
            } else {
                l.mod_floor(&r)
            };
            let v = Value::Decimal(result);
            num::check_limits(&v)?;
            Ok(v)
        }
    }
}

fn calculate(op: ArithOp, lv: &Value, rv: &Value) -> Result<Value> {
    let class = op.class_name();
    let sym = op.symbol();
    let l = arith_cast(lv, sym, class)?;
    let r = arith_cast(rv, sym, class)?;
    if op == ArithOp::Pow {
        num::check_power(&l, &r)?;
    }
    let result = match (Num::of(&l), Num::of(&r)) {
        (Some(a), Some(b)) => match op {
            ArithOp::Add => num::arith(BinOp::Add, &a, &b)?.into_value(),
            ArithOp::Sub => num::arith(BinOp::Sub, &a, &b)?.into_value(),
            ArithOp::Mul => num::arith(BinOp::Mul, &a, &b)?.into_value(),
            ArithOp::Pow => num::pow(&a, &b)?.into_value(),
            ArithOp::Div | ArithOp::Mod => unreachable!("handled in eval_arithmetic"),
        },
        _ => non_numeric_arith(op, &l, &r)?,
    };
    num::check_limits(&result)?;
    if let Value::Float(f) = result {
        if !f.is_finite() && num::num_is_finite(&l) && num::num_is_finite(&r) {
            return Err(Error::invalid_value(format!(
                "Result of {} {} {} is not a finite number",
                l.to_ruby_s(),
                sym,
                r.to_ruby_s()
            )));
        }
    }
    Ok(result)
}

/// Arithmetic on non numeric operands that Ruby supports (array `+`, `-`, `*`).
fn non_numeric_arith(op: ArithOp, l: &Value, r: &Value) -> Result<Value> {
    match (op, l, r) {
        (ArithOp::Add, Value::Array(a), Value::Array(b)) => {
            let mut out = a.clone();
            out.extend(b.iter().cloned());
            Ok(Value::Array(out))
        }
        (ArithOp::Sub, Value::Array(a), Value::Array(b)) => Ok(Value::Array(
            a.iter()
                .filter(|x| !b.iter().any(|y| y.ruby_eq(x)))
                .cloned()
                .collect(),
        )),
        (ArithOp::Mul, Value::Array(a), Value::Integer(n)) => {
            let n = n
                .to_usize()
                .ok_or_else(|| Error::invalid_value("negative argument"))?;
            let mut out = Vec::with_capacity(a.len() * n);
            for _ in 0..n {
                out.extend(a.iter().cloned());
            }
            Ok(Value::Array(out))
        }
        _ => Err(Error::incompatible(format!(
            "{} can't be coerced into {}",
            r.ruby_class(),
            l.ruby_class()
        ))),
    }
}

// --------------------------------------------------------------------- bitwise

fn eval_bitwise(op: BitOp, l: Value, r: Value) -> Result<Value> {
    num::check_limits(&l)?;
    num::check_limits(&r)?;
    let result = match (&l, &r) {
        (Value::Integer(a), Value::Integer(b)) => Value::Integer(match op {
            BitOp::Or => a | b,
            BitOp::And => a & b,
            BitOp::ShiftLeft => {
                num::check_shift(a, b)?;
                shift(a, b, true)
            }
            BitOp::ShiftRight => {
                num::check_shift(a, &(-b))?;
                shift(a, b, false)
            }
        }),
        (Value::Bool(a), other) if matches!(op, BitOp::Or | BitOp::And) => {
            Value::Bool(if op == BitOp::Or {
                *a || other.truthy()
            } else {
                *a && other.truthy()
            })
        }
        (Value::Nil, other) if matches!(op, BitOp::Or | BitOp::And) => {
            Value::Bool(op == BitOp::Or && other.truthy())
        }
        (Value::Integer(_), other) => {
            return Err(Error::incompatible(format!(
                "{} requires integer operands, but got {}",
                op.class_name(),
                other.ruby_class()
            )))
        }
        (other, _) => {
            return Err(Error::incompatible(format!(
                "{} requires integer operands, but got {}",
                op.class_name(),
                other.ruby_class()
            )))
        }
    };
    num::check_limits(&result)?;
    Ok(result)
}

fn shift(a: &BigInt, bits: &BigInt, left: bool) -> BigInt {
    let left = if bits.is_negative() { !left } else { left };
    let n = bits.abs();
    match n.to_usize() {
        Some(n) if left => a << n,
        Some(n) => a >> n,
        None if left => a.clone(), // unreachable: rejected by check_shift
        None => {
            if a.is_negative() {
                BigInt::from(-1)
            } else {
                BigInt::zero()
            }
        }
    }
}

// ----------------------------------------------------------------- comparators

fn cmp_cast(v: Value) -> Value {
    match &v {
        Value::String(s) => num::parse_string(s).unwrap_or(v),
        _ => v,
    }
}

fn responds_to_ordering(v: &Value) -> bool {
    matches!(
        v,
        Value::Integer(_)
            | Value::Float(_)
            | Value::Decimal(_)
            | Value::String(_)
            | Value::Date(_)
            | Value::DateTime(_)
    )
}

fn eval_comparator(op: CmpOp, l: Value, r: Value, v35: bool) -> Result<Value> {
    let (l, r) = if v35 {
        (
            crate::compat35::comparator_cast(l),
            crate::compat35::comparator_cast(r),
        )
    } else {
        (cmp_cast(l), cmp_cast(r))
    };
    match op {
        CmpOp::Eq => return Ok(Value::Bool(l.ruby_eq(&r))),
        CmpOp::Ne => return Ok(Value::Bool(!l.ruby_eq(&r))),
        _ => {}
    }
    if !responds_to_ordering(&l) || !responds_to_ordering(&r) {
        return Err(Error::invalid_operator(op.class_name(), op.symbol()));
    }
    let ord = match (Num::of(&l), Num::of(&r)) {
        (Some(a), Some(b)) => match num::cmp(&a, &b) {
            Some(o) => Some(o),
            None => return Ok(Value::Bool(false)), // NaN
        },
        _ => match (&l, &r) {
            (Value::String(a), Value::String(b)) => Some(a.as_bytes().cmp(b.as_bytes())),
            _ => datetime::compare(&l, &r),
        },
    };
    let ord = ord.ok_or_else(|| {
        Error::incompatible(format!(
            "comparison of {} with {} failed",
            l.ruby_class(),
            r.inspect()
        ))
    })?;
    Ok(Value::Bool(match op {
        CmpOp::Lt => ord == Ordering::Less,
        CmpOp::Gt => ord == Ordering::Greater,
        CmpOp::Le => ord != Ordering::Greater,
        CmpOp::Ge => ord != Ordering::Less,
        CmpOp::Eq | CmpOp::Ne => unreachable!(),
    }))
}

// ---------------------------------------------------------------------- access

fn index_to_i64(index: &Value) -> Result<i64> {
    match index {
        Value::Integer(i) => i
            .to_i64()
            .ok_or_else(|| Error::incompatible("bignum too big to convert into 'long'")),
        Value::Float(_) | Value::Decimal(_) => num::to_i64(index),
        other => Err(Error::incompatible(format!(
            "no implicit conversion of {} into Integer",
            other.ruby_class()
        ))),
    }
}

fn access_read(structure: &Value, index: &Value) -> Result<Value> {
    match structure {
        Value::Array(items) => {
            let i = index_to_i64(index)?;
            let len = items.len() as i64;
            let i = if i < 0 { i + len } else { i };
            Ok(if i >= 0 && i < len {
                items[i as usize].clone()
            } else {
                Value::Nil
            })
        }
        Value::Hash(h) => Ok(match index {
            Value::String(k) => h.get(k).cloned().unwrap_or(Value::Nil),
            _ => Value::Nil,
        }),
        Value::String(s) => match index {
            Value::String(needle) => Ok(if s.contains(needle.as_str()) {
                Value::String(needle.clone())
            } else {
                Value::Nil
            }),
            other => {
                let i = index_to_i64(other)?;
                let chars: Vec<char> = s.chars().collect();
                let len = chars.len() as i64;
                let i = if i < 0 { i + len } else { i };
                Ok(if i >= 0 && i < len {
                    Value::String(chars[i as usize].to_string())
                } else {
                    Value::Nil
                })
            }
        },
        other => Err(Error::incompatible(format!(
            "Dentaku::AST::Access requires an indexable structure, but got {}",
            other.ruby_class()
        ))),
    }
}

fn member_read(structure: &Value, member: &str, case_sensitive: bool) -> Result<Value> {
    let hash = match structure {
        Value::Hash(h) => h,
        other => {
            return Err(Error::incompatible(format!(
                "Dentaku::AST::MemberAccess requires a hash, but got {}",
                other.ruby_class()
            )))
        }
    };
    if let Some(v) = hash.get(member) {
        return Ok(v.clone());
    }
    if !case_sensitive {
        let lower = member.to_lowercase();
        if let Some((_, v)) = hash.iter().find(|(k, _)| k.to_lowercase() == lower) {
            return Ok(v.clone());
        }
    }
    let keys: Vec<String> = hash
        .keys()
        .map(|k| Value::String(k.clone()).inspect())
        .collect();
    let mut message = format!("no key '{}' in [{}]", member, keys.join(", "));
    let prefix = format!("{}.", member);
    if let Some(dotted) = hash.keys().find(|k| k.starts_with(&prefix)) {
        message.push_str(&format!(
            "; member access only reads keys that look like identifiers, use brackets for '{}'",
            dotted
        ));
    }
    Err(Error::invalid_value(message))
}

/// `structure[index]` as plain Ruby (dentaku 3.5 `Access`).
fn access_read_v35(structure: &Value, index: &Value) -> Result<Value> {
    use crate::compat35::runtime;
    match structure {
        Value::Nil => Err(runtime(
            "NoMethodError",
            "undefined method `[]' for nil:NilClass",
        )),
        Value::Integer(n) => {
            // Integer#[] is bit reference
            let i = index_to_i64(index).map_err(|e| runtime("TypeError", e.message()))?;
            Ok(Value::from(if i < 0 {
                0
            } else {
                ((n >> (i as usize)) & BigInt::from(1))
                    .to_i64()
                    .unwrap_or(0)
            }))
        }
        Value::Array(_) | Value::String(_) => {
            if matches!(structure, Value::Array(_))
                && !matches!(
                    index,
                    Value::Integer(_) | Value::Float(_) | Value::Decimal(_)
                )
            {
                return Err(runtime(
                    "TypeError",
                    format!(
                        "no implicit conversion of {} into Integer",
                        index.ruby_class()
                    ),
                ));
            }
            access_read(structure, index)
        }
        Value::Hash(_) => access_read(structure, index),
        other => Err(runtime(
            "NoMethodError",
            format!(
                "undefined method `[]' for {}:{}",
                other.inspect(),
                other.ruby_class()
            ),
        )),
    }
}
