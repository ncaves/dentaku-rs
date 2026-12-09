//! Port of `Dentaku::Parser`: the same operator/output stack algorithm, so
//! precedence, associativity and edge cases match the Ruby gem exactly.

use std::sync::Arc;

use crate::ast::{ArithOp, BitOp, CmpOp, LiteralKind, Node};
use crate::error::{Error, ParseReason, Result};
use crate::functions::{self, FunctionDef};
use crate::tokenizer::{CaseTok, CombinatorTok, ComparatorTok, GroupingTok, OperatorTok, Token};

const UNLIMITED: usize = usize::MAX;

/// Entries of the operations stack (the Ruby parser pushes AST classes).
#[derive(Clone, Debug)]
enum Op {
    Arith(ArithOp),
    Percentage,
    Negate,
    Bit(BitOp),
    Cmp(CmpOp),
    And,
    Or,
    Xor,
    Not,
    Func(Arc<FunctionDef>),
    Case,
    CaseWhen,
    CaseThen,
    CaseElse,
    CaseSwitch,
    CaseConditional,
    Access,
    Array,
    Grouping,
}

impl Op {
    fn same(&self, other: &Op) -> bool {
        match (self, other) {
            (Op::Func(a), Op::Func(b)) => Arc::ptr_eq(a, b),
            (Op::Arith(a), Op::Arith(b)) => a == b,
            (Op::Bit(a), Op::Bit(b)) => a == b,
            (Op::Cmp(a), Op::Cmp(b)) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }

    fn arity(&self) -> Option<usize> {
        match self {
            Op::Arith(ArithOp::Mod) | Op::Access => Some(2),
            Op::Percentage
            | Op::Negate
            | Op::Not
            | Op::CaseWhen
            | Op::CaseThen
            | Op::CaseElse
            | Op::CaseSwitch => Some(1),
            Op::Func(def) => def.arity,
            _ => None,
        }
    }

    fn min_param_count(&self) -> Option<usize> {
        match self {
            Op::Case | Op::CaseConditional => Some(2),
            Op::Array => Some(0),
            Op::Func(def) => Some(def.min),
            _ => self.arity(),
        }
    }

    fn max_param_count(&self) -> Option<usize> {
        match self {
            Op::Case | Op::Array => Some(UNLIMITED),
            Op::CaseConditional => Some(2),
            Op::Func(def) => Some(def.max.unwrap_or(UNLIMITED)),
            _ => self.arity(),
        }
    }

    fn precedence(&self) -> i32 {
        match self {
            Op::Arith(ArithOp::Add) | Op::Arith(ArithOp::Sub) => 10,
            Op::Arith(ArithOp::Mul) | Op::Arith(ArithOp::Div) | Op::Arith(ArithOp::Mod) => 20,
            Op::Arith(ArithOp::Pow) | Op::Percentage => 30,
            Op::Negate => 40,
            Op::Cmp(_) => 5,
            Op::Not => 3,
            _ => 0,
        }
    }

    /// `klass < AST::Operation`
    fn is_operation(&self) -> bool {
        matches!(
            self,
            Op::Arith(_)
                | Op::Percentage
                | Op::Negate
                | Op::Bit(_)
                | Op::Cmp(_)
                | Op::And
                | Op::Or
                | Op::Xor
                | Op::Not
                | Op::CaseWhen
        )
    }

    fn is_prefix(&self) -> bool {
        matches!(self, Op::Negate | Op::Not)
    }

    fn is_right_associative(&self) -> bool {
        matches!(self, Op::Negate | Op::Not)
    }

    fn class_name(&self) -> String {
        match self {
            Op::Arith(a) => a.class_name().to_string(),
            Op::Percentage => "Dentaku::AST::Percentage".into(),
            Op::Negate => "Dentaku::AST::Negation".into(),
            Op::Bit(BitOp::Or) => "Dentaku::AST::BitwiseOr".into(),
            Op::Bit(BitOp::And) => "Dentaku::AST::BitwiseAnd".into(),
            Op::Bit(BitOp::ShiftLeft) => "Dentaku::AST::BitwiseShiftLeft".into(),
            Op::Bit(BitOp::ShiftRight) => "Dentaku::AST::BitwiseShiftRight".into(),
            Op::Cmp(_) => "Dentaku::AST::Comparator".into(),
            Op::And => "Dentaku::AST::And".into(),
            Op::Or => "Dentaku::AST::Or".into(),
            Op::Xor => "Dentaku::AST::ExclusiveOr".into(),
            Op::Not => "Dentaku::AST::Not".into(),
            Op::Func(def) => def.class_name(),
            Op::Case => "Dentaku::AST::Case".into(),
            Op::CaseWhen => "Dentaku::AST::CaseWhen".into(),
            Op::CaseThen => "Dentaku::AST::CaseThen".into(),
            Op::CaseElse => "Dentaku::AST::CaseElse".into(),
            Op::CaseSwitch => "Dentaku::AST::CaseSwitchVariable".into(),
            Op::CaseConditional => "Dentaku::AST::CaseConditional".into(),
            Op::Access => "Dentaku::AST::Access".into(),
            Op::Array => "Dentaku::AST::Array".into(),
            Op::Grouping => "Dentaku::AST::Grouping".into(),
        }
    }
}

fn expected(min: usize, max: usize) -> String {
    if min == max {
        min.to_string()
    } else if max == UNLIMITED {
        format!("{}..Infinity", min)
    } else {
        format!("{}..{}", min, max)
    }
}

pub(crate) type FunctionLookup<'a> = &'a dyn Fn(&str) -> Option<Arc<FunctionDef>>;

pub(crate) struct Parser<'a> {
    input: Vec<Token>,
    output: Vec<Node>,
    operations: Vec<Op>,
    arities: Vec<usize>,
    lookup: FunctionLookup<'a>,
    case_sensitive: bool,
    /// dentaku 3.5 parser rules
    v35: bool,
    skip_indices: Vec<usize>,
}

impl<'a> Parser<'a> {
    pub fn new(
        input: Vec<Token>,
        lookup: FunctionLookup<'a>,
        case_sensitive: bool,
        v35: bool,
    ) -> Self {
        Parser {
            input,
            output: Vec::new(),
            operations: Vec::new(),
            arities: Vec::new(),
            lookup,
            case_sensitive,
            v35,
            skip_indices: Vec::new(),
        }
    }

    pub fn parse(mut self) -> Result<Node> {
        if self.input.is_empty() {
            return Ok(Node::Nil);
        }
        let mut i = 0;
        while i < self.input.len() {
            if self.skip_indices.contains(&i) {
                i += 1;
                continue;
            }
            let token = self.input[i].clone();
            let lookahead = self.input.get(i + 1).cloned();
            self.process_token(token, lookahead.as_ref(), i)?;
            i += 1;
        }
        while !self.operations.is_empty() {
            self.consume(2)?;
        }
        if self.output.len() != 1 {
            return Err(Error::invalid_statement());
        }
        Ok(self.output.pop().expect("one node"))
    }

    fn consume(&mut self, count: usize) -> Result<()> {
        let operation = self.operations.pop().ok_or_else(Error::invalid_statement)?;
        if matches!(operation, Op::Grouping) {
            return Err(Error::invalid_statement());
        }
        let output_size = self.output.len();
        let args_size = operation.arity().unwrap_or(count);
        let min_size = operation
            .arity()
            .or(operation.min_param_count())
            .unwrap_or(count);
        let max_size = operation
            .arity()
            .or(operation.max_param_count())
            .unwrap_or(count);

        if output_size < min_size || args_size < min_size {
            return Err(Error::parse(
                ParseReason::TooFewOperands,
                format!(
                    "{} has too few operands (given {}, expected {})",
                    operation.class_name(),
                    output_size,
                    expected(min_size, max_size)
                ),
            ));
        }
        if (output_size > max_size && self.operations.is_empty()) || args_size > max_size {
            return Err(Error::parse(
                ParseReason::TooManyOperands,
                format!(
                    "{} has too many operands (given {}, expected {})",
                    operation.class_name(),
                    output_size,
                    expected(min_size, max_size)
                ),
            ));
        }

        if matches!(operation, Op::Array) && self.output.is_empty() {
            // special case: empty array literal '{}'
            self.output.push(Node::Array(vec![]));
            return Ok(());
        }
        if output_size < args_size {
            return Err(Error::invalid_statement());
        }
        let args = self.output.split_off(output_size - args_size);
        let node = build(operation, args, self.v35)?;
        self.output.push(node);
        Ok(())
    }

    fn consume_until(&mut self, targets: &[Op]) -> Result<()> {
        while let Some(last) = self.operations.last() {
            if targets.iter().any(|t| t.same(last)) {
                break;
            }
            self.consume(2)?;
        }
        Ok(())
    }

    fn process_token(
        &mut self,
        token: Token,
        lookahead: Option<&Token>,
        index: usize,
    ) -> Result<()> {
        match token {
            Token::DateTime(v) => self.output.push(Node::Literal {
                value: v,
                kind: LiteralKind::DateTime,
            }),
            Token::Numeric(v) => self.output.push(Node::Literal {
                value: v,
                kind: LiteralKind::Numeric,
            }),
            Token::Logical(b) => self.output.push(Node::Literal {
                value: b.into(),
                kind: LiteralKind::Logical,
            }),
            Token::Str(s) => self.output.push(Node::Literal {
                value: s.into(),
                kind: LiteralKind::String,
            }),
            Token::Identifier(name) => {
                let name = if self.case_sensitive {
                    name
                } else {
                    name.to_lowercase()
                };
                self.output.push(Node::Identifier(name));
            }
            Token::Operator(_) | Token::Comparator(_) | Token::Combinator(_) => {
                self.handle_operator(&token, lookahead)?
            }
            Token::Null => self.output.push(Node::Nil),
            Token::Function(name) => self.handle_function(&name)?,
            Token::Case(c) => self.handle_case(c)?,
            Token::LBracket => self.operations.push(Op::Access),
            Token::RBracket => {
                while let Some(last) = self.operations.last() {
                    if matches!(last, Op::Access) {
                        break;
                    }
                    self.consume(2)?;
                }
                if !matches!(self.operations.last(), Some(Op::Access)) {
                    return Err(Error::parse(
                        ParseReason::UnbalancedBracket,
                        "Unbalanced bracket",
                    ));
                }
                self.consume(2)?;
            }
            Token::MemberAccess(member) => {
                let structure = self.output.pop().ok_or_else(Error::invalid_statement)?;
                self.output.push(Node::MemberAccess {
                    structure: Box::new(structure),
                    member,
                    case_sensitive: self.case_sensitive,
                });
            }
            Token::ArrayStart => {
                self.operations.push(Op::Array);
                self.arities.push(0);
            }
            Token::ArrayEnd => {
                while let Some(last) = self.operations.last() {
                    if matches!(last, Op::Array) {
                        break;
                    }
                    self.consume(2)?;
                }
                if !matches!(self.operations.last(), Some(Op::Array)) {
                    return Err(Error::parse(
                        ParseReason::UnbalancedBracket,
                        "Unbalanced bracket",
                    ));
                }
                let n = self.arities.pop().ok_or_else(Error::invalid_statement)?;
                self.consume(n + 1)?;
            }
            Token::Grouping(g) => self.handle_grouping(g, lookahead, index)?,
            Token::Whitespace => {}
        }
        Ok(())
    }

    fn handle_operator(&mut self, token: &Token, lookahead: Option<&Token>) -> Result<()> {
        let op = match token {
            Token::Operator(o) => match o {
                OperatorTok::Pow => Op::Arith(ArithOp::Pow),
                OperatorTok::Add => Op::Arith(ArithOp::Add),
                OperatorTok::Subtract => Op::Arith(ArithOp::Sub),
                OperatorTok::Multiply => Op::Arith(ArithOp::Mul),
                OperatorTok::Divide => Op::Arith(ArithOp::Div),
                OperatorTok::Mod => {
                    // Modulo.resolve_class: `5%` (end, operator or `)` next) is a percentage
                    let percentage = matches!(
                        lookahead,
                        None | Some(Token::Operator(_)) | Some(Token::Grouping(GroupingTok::Close))
                    );
                    if percentage {
                        Op::Percentage
                    } else {
                        Op::Arith(ArithOp::Mod)
                    }
                }
                OperatorTok::BitOr => Op::Bit(BitOp::Or),
                OperatorTok::BitAnd => Op::Bit(BitOp::And),
                OperatorTok::BitShiftLeft => Op::Bit(BitOp::ShiftLeft),
                OperatorTok::BitShiftRight => Op::Bit(BitOp::ShiftRight),
                OperatorTok::Negate => Op::Negate,
            },
            Token::Comparator(c) => Op::Cmp(match c {
                ComparatorTok::Lt => CmpOp::Lt,
                ComparatorTok::Gt => CmpOp::Gt,
                ComparatorTok::Le => CmpOp::Le,
                ComparatorTok::Ge => CmpOp::Ge,
                ComparatorTok::Ne => CmpOp::Ne,
                ComparatorTok::Eq => CmpOp::Eq,
            }),
            Token::Combinator(c) => match c {
                CombinatorTok::And => Op::And,
                CombinatorTok::Or => Op::Or,
                CombinatorTok::Xor => Op::Xor,
                CombinatorTok::Not => Op::Not,
            },
            _ => return Err(Error::invalid_statement()),
        };

        if op.is_prefix() {
            // nothing to fold: the operand comes after
        } else if op.is_right_associative() {
            while self
                .operations
                .last()
                .is_some_and(|l| l.is_operation() && op.precedence() < l.precedence())
            {
                self.consume(2)?;
            }
        } else {
            while self
                .operations
                .last()
                .is_some_and(|l| l.is_operation() && op.precedence() <= l.precedence())
            {
                self.consume(2)?;
            }
        }
        self.operations.push(op);
        Ok(())
    }

    fn handle_function(&mut self, name: &str) -> Result<()> {
        let def = (self.lookup)(name).ok_or_else(|| {
            Error::parse(
                ParseReason::UndefinedFunction,
                format!("Undefined function {}", name),
            )
        })?;
        self.arities.push(0);
        self.operations.push(Op::Func(def));
        Ok(())
    }

    fn bump_arity(&mut self) {
        if let Some(a) = self.arities.last_mut() {
            *a += 1;
        }
    }

    fn handle_case(&mut self, token: CaseTok) -> Result<()> {
        // always operate on the innermost CASE on the stack
        let case_index = self.operations.iter().rposition(|o| matches!(o, Op::Case));
        let token_index = case_index.map_or(0, |i| i + 1);
        let at = |ops: &Vec<Op>| ops.get(token_index).cloned();

        match token {
            CaseTok::Open => {
                self.operations.push(Op::Case);
                self.arities.push(0);
            }
            CaseTok::Close => {
                match at(&self.operations) {
                    Some(Op::CaseThen) => {
                        self.consume_until(&[Op::Case])?;
                        self.operations.push(Op::CaseConditional);
                        self.consume(2)?;
                        self.bump_arity();
                    }
                    Some(Op::CaseElse) => {
                        self.consume_until(&[Op::Case])?;
                        self.bump_arity();
                    }
                    _ => {}
                }
                if !matches!(self.operations.last(), Some(Op::Case)) {
                    return Err(Error::parse(
                        ParseReason::UnprocessedToken,
                        "Unprocessed token close",
                    ));
                }
                let n = self.arities.pop().ok_or_else(Error::invalid_statement)?;
                self.consume(n + 1)?;
            }
            CaseTok::When => {
                match at(&self.operations) {
                    Some(Op::CaseThen) => {
                        // close out the previous WHEN/THEN pair
                        self.consume_until(&[Op::CaseWhen, Op::Case])?;
                        self.operations.push(Op::CaseConditional);
                        self.consume(2)?;
                        self.bump_arity();
                    }
                    _ if self.v35 => {
                        // 3.5: only right after the switch operand
                        if matches!(self.operations.last(), Some(Op::Case)) {
                            self.operations.push(Op::CaseSwitch);
                            self.consume(2)?;
                        }
                    }
                    None => {
                        self.consume_until(&[Op::Case])?;
                        self.operations.push(Op::CaseSwitch);
                        self.consume(2)?;
                    }
                    Some(op) if !matches!(op, Op::CaseWhen) && op.is_operation() => {
                        // first WHEN after an unparenthesized switch expression
                        self.consume_until(&[Op::Case])?;
                        self.operations.push(Op::CaseSwitch);
                        self.consume(2)?;
                    }
                    _ => {}
                }
                self.operations.push(Op::CaseWhen);
            }
            CaseTok::Then => {
                if matches!(at(&self.operations), Some(Op::CaseWhen)) {
                    self.consume_until(&[Op::CaseThen, Op::Case])?;
                }
                self.operations.push(Op::CaseThen);
            }
            CaseTok::Else => {
                if matches!(at(&self.operations), Some(Op::CaseThen)) {
                    self.consume_until(&[Op::Case])?;
                    self.operations.push(Op::CaseConditional);
                    self.consume(2)?;
                    self.bump_arity();
                }
                self.operations.push(Op::CaseElse);
            }
        }
        Ok(())
    }

    fn handle_grouping(
        &mut self,
        token: GroupingTok,
        lookahead: Option<&Token>,
        index: usize,
    ) -> Result<()> {
        match token {
            GroupingTok::Open => {
                if lookahead.is_some_and(Token::has_close_value) {
                    // empty grouping (function with zero arguments); 3.5 skips the
                    // *first* token equal to the lookahead (`tokens.index`), which
                    // is not always the one that follows
                    let skip = if self.v35 {
                        let la = lookahead.cloned();
                        self.input
                            .iter()
                            .position(|t| la.as_ref().is_some_and(|l| same_token(t, l)))
                    } else {
                        Some(index + 1)
                    };
                    if let Some(i) = skip {
                        self.skip_indices.push(i);
                    }
                    self.arities.pop();
                    self.consume(0)?;
                } else {
                    self.operations.push(Op::Grouping);
                }
            }
            GroupingTok::Close => {
                while let Some(last) = self.operations.last() {
                    if matches!(last, Op::Grouping) {
                        break;
                    }
                    self.consume(2)?;
                }
                match self.operations.pop() {
                    Some(Op::Grouping) => {}
                    _ => {
                        return Err(Error::parse(
                            ParseReason::UnbalancedParenthesis,
                            "Unbalanced parenthesis",
                        ))
                    }
                }
                if matches!(self.operations.last(), Some(Op::Func(_))) {
                    let n = self.arities.pop().ok_or_else(Error::invalid_statement)?;
                    self.consume(n + 1)?;
                }
            }
            GroupingTok::Comma => {
                if self.arities.is_empty() {
                    return Err(Error::invalid_statement());
                }
                self.bump_arity();
                while let Some(last) = self.operations.last() {
                    if matches!(last, Op::Grouping | Op::Array) {
                        break;
                    }
                    self.consume(2)?;
                }
            }
        }
        Ok(())
    }
}

/// `operation.new(*args)`
/// `Token#==`: same category and value (only used for closing tokens)
fn same_token(a: &Token, b: &Token) -> bool {
    match (a, b) {
        (Token::Grouping(x), Token::Grouping(y)) => x == y,
        (Token::Case(x), Token::Case(y)) => x == y,
        _ => false,
    }
}

fn build(op: Op, mut args: Vec<Node>, v35: bool) -> Result<Node> {
    // Ruby's `operation.new(*args)` raises ArgumentError on a wrong count
    let fixed = match op {
        Op::Arith(_)
        | Op::Bit(_)
        | Op::Cmp(_)
        | Op::And
        | Op::Or
        | Op::Xor
        | Op::CaseConditional
        | Op::Access => Some(2),
        Op::Percentage
        | Op::Negate
        | Op::Not
        | Op::CaseWhen
        | Op::CaseThen
        | Op::CaseElse
        | Op::CaseSwitch => Some(1),
        _ => None,
    };
    if let Some(n) = fixed {
        if args.len() != n {
            return Err(Error::invalid_value(format!(
                "wrong number of arguments (given {}, expected {})",
                args.len(),
                n
            )));
        }
    }
    let mut take = |i: usize| std::mem::replace(&mut args[i], Node::Nil);
    Ok(match op {
        Op::Arith(a) => {
            let (l, r) = (take(0), take(1));
            Node::arithmetic(a, l, r, v35)?
        }
        Op::Percentage => Node::percentage(take(0), v35)?,
        Op::Negate => Node::negation(take(0), v35)?,
        Op::Bit(b) => {
            let (l, r) = (take(0), take(1));
            Node::Bitwise {
                op: b,
                left: Box::new(l),
                right: Box::new(r),
            }
        }
        Op::Cmp(c) => {
            let (l, r) = (take(0), take(1));
            Node::Comparator {
                op: c,
                left: Box::new(l),
                right: Box::new(r),
            }
        }
        Op::And => {
            let (l, r) = (take(0), take(1));
            Node::combinator("and", l, r, v35)?
        }
        Op::Or => {
            let (l, r) = (take(0), take(1));
            Node::combinator("or", l, r, v35)?
        }
        Op::Xor => {
            let (l, r) = (take(0), take(1));
            Node::combinator("xor", l, r, v35)?
        }
        Op::Not => Node::not(take(0), v35)?,
        Op::Func(def) => functions::build(def, args)?,
        Op::Case => Node::case(args)?,
        Op::CaseWhen => Node::CaseWhen(Box::new(take(0))),
        Op::CaseThen => Node::CaseThen(Box::new(take(0))),
        Op::CaseElse => Node::CaseElse(Box::new(take(0))),
        Op::CaseSwitch => Node::CaseSwitchVariable(Box::new(take(0))),
        Op::CaseConditional => {
            let (w, t) = (take(0), take(1));
            Node::case_conditional(w, t)?
        }
        Op::Access => {
            let (s, i) = (take(0), take(1));
            Node::Access(Box::new(s), Box::new(i))
        }
        Op::Array => Node::Array(args),
        Op::Grouping => return Err(Error::invalid_statement()),
    })
}
