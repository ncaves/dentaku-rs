//! `Dentaku::Calculator` and `Dentaku::BulkExpressionSolver`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use indexmap::IndexMap;

use crate::ast::{Entry, Node, Scope, Type};
use crate::error::{uniq, Error, ErrorKind, Result};
use crate::functions::{self, Arity, FunctionDef};
use crate::parser::Parser;
use crate::tokenizer::{self, TokenizeOptions};
use crate::value::Value;

/// Function aliases: canonical name => alternative names (`Dentaku.aliases`).
pub type Aliases = IndexMap<String, Vec<String>>;

fn global_aliases() -> &'static RwLock<Aliases> {
    static A: OnceLock<RwLock<Aliases>> = OnceLock::new();
    A.get_or_init(|| RwLock::new(IndexMap::new()))
}

/// `Dentaku.aliases = { round: ['rnd'] }`
pub fn set_aliases(aliases: Aliases) {
    *global_aliases().write().expect("aliases lock") = aliases;
}

/// `Dentaku::Calculator.add_function`: registers a function for every calculator.
pub fn add_global_function<F>(name: &str, ty: Type, arity: Arity, f: F)
where
    F: Fn(&[Value]) -> std::result::Result<Value, Error> + Send + Sync + 'static,
{
    let def = FunctionDef::custom(name, ty, arity, false, Arc::new(f));
    functions::global_registry()
        .write()
        .expect("registry lock")
        .insert(name.to_lowercase(), Arc::new(def));
}

/// Anything that can be passed as the data of an evaluation
/// (`calculator.evaluate("x + 1", x: 2)` in Ruby).
pub trait Bindings {
    fn bindings(&self) -> Vec<(String, Value)>;
}

impl Bindings for () {
    fn bindings(&self) -> Vec<(String, Value)> {
        Vec::new()
    }
}

macro_rules! impl_bindings_for_map {
    ($($t:ident),*) => {
        $(impl<K: AsRef<str>, V: Clone + Into<Value>> Bindings for $t<K, V> {
            fn bindings(&self) -> Vec<(String, Value)> {
                self.iter().map(|(k, v)| (k.as_ref().to_string(), v.clone().into())).collect()
            }
        })*
    };
}
impl_bindings_for_map!(HashMap, IndexMap, BTreeMap);

impl<K: AsRef<str>, V: Clone + Into<Value>> Bindings for [(K, V)] {
    fn bindings(&self) -> Vec<(String, Value)> {
        self.iter()
            .map(|(k, v)| (k.as_ref().to_string(), v.clone().into()))
            .collect()
    }
}

impl<K: AsRef<str>, V: Clone + Into<Value>, const N: usize> Bindings for [(K, V); N] {
    fn bindings(&self) -> Vec<(String, Value)> {
        self.as_slice().bindings()
    }
}

impl<K: AsRef<str>, V: Clone + Into<Value>> Bindings for Vec<(K, V)> {
    fn bindings(&self) -> Vec<(String, Value)> {
        self.as_slice().bindings()
    }
}

impl Bindings for Value {
    fn bindings(&self) -> Vec<(String, Value)> {
        match self {
            Value::Hash(h) => h.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            _ => Vec::new(),
        }
    }
}

#[cfg(feature = "json")]
impl Bindings for serde_json::Value {
    fn bindings(&self) -> Vec<(String, Value)> {
        match self {
            serde_json::Value::Object(o) => {
                o.iter().map(|(k, v)| (k.clone(), Value::from(v))).collect()
            }
            _ => Vec::new(),
        }
    }
}

/// Which version of the Ruby gem to emulate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Dialect {
    /// dentaku 4.2.x (Ruby >= 3.1, bigdecimal >= 3.1)
    #[default]
    Dentaku42,
    /// dentaku 3.5.x on Ruby 2.7 (bigdecimal 2.0): no `NOT`/`!`/`xor`
    /// operators nor `.member` access, operands cast through `to_s`,
    /// no short-circuit in dependency analysis, float based
    /// `ROUNDUP`/`ROUNDDOWN`, `nil[...]` raises...
    Dentaku35,
}

/// Options of `Dentaku::Calculator.new(...)`.
#[derive(Clone, Debug)]
pub struct CalculatorOptions {
    pub case_sensitive: bool,
    /// `nil` in Ruby means "use `Dentaku.aliases`"
    pub aliases: Option<Aliases>,
    pub nested_data_support: bool,
    pub raw_date_literals: bool,
    pub cache_ast: bool,
    pub dialect: Dialect,
}

impl Default for CalculatorOptions {
    fn default() -> Self {
        CalculatorOptions {
            case_sensitive: false,
            aliases: None,
            nested_data_support: true,
            raw_date_literals: true,
            cache_ast: false,
            dialect: Dialect::Dentaku42,
        }
    }
}

/// The formula evaluator.
pub struct Calculator {
    memory: IndexMap<String, Entry>,
    options: CalculatorOptions,
    functions: HashMap<String, Arc<FunctionDef>>,
    ast_cache: Mutex<HashMap<String, Arc<Node>>>,
}

impl Default for Calculator {
    fn default() -> Self {
        Calculator::new()
    }
}

impl Clone for Calculator {
    fn clone(&self) -> Self {
        Calculator {
            memory: self.memory.clone(),
            options: self.options.clone(),
            functions: self.functions.clone(),
            ast_cache: Mutex::new(self.ast_cache.lock().map(|c| c.clone()).unwrap_or_default()),
        }
    }
}

impl Calculator {
    pub fn new() -> Self {
        Calculator::with_options(CalculatorOptions::default())
    }

    pub fn with_options(options: CalculatorOptions) -> Self {
        Calculator {
            memory: IndexMap::new(),
            options,
            functions: HashMap::new(),
            ast_cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn options(&self) -> &CalculatorOptions {
        &self.options
    }

    fn v35(&self) -> bool {
        self.options.dialect == Dialect::Dentaku35
    }

    pub fn case_sensitive(&self) -> bool {
        self.options.case_sensitive
    }

    // ------------------------------------------------------------ functions

    /// `calculator.add_function(:name, :type, ->(a, b) { ... })`
    pub fn add_function<F>(&mut self, name: &str, ty: Type, arity: Arity, f: F) -> &mut Self
    where
        F: Fn(&[Value]) -> std::result::Result<Value, Error> + Send + Sync + 'static,
    {
        self.register(name, ty, arity, false, Arc::new(f))
    }

    /// `add_function(..., volatile: true)`: never evaluated during dependency analysis.
    pub fn add_volatile_function<F>(
        &mut self,
        name: &str,
        ty: Type,
        arity: Arity,
        f: F,
    ) -> &mut Self
    where
        F: Fn(&[Value]) -> std::result::Result<Value, Error> + Send + Sync + 'static,
    {
        self.register(name, ty, arity, true, Arc::new(f))
    }

    fn register(
        &mut self,
        name: &str,
        ty: Type,
        arity: Arity,
        volatile: bool,
        f: functions::CustomFn,
    ) -> &mut Self {
        let def = FunctionDef::custom(name, ty, arity, volatile, f);
        self.functions.insert(name.to_lowercase(), Arc::new(def));
        self.clear_cache();
        self
    }

    fn lookup_function(&self, name: &str) -> Option<Arc<FunctionDef>> {
        let name = name.to_lowercase();
        if let Some(f) = self.functions.get(&name) {
            return Some(f.clone());
        }
        if let Some(f) = functions::global_registry()
            .read()
            .ok()
            .and_then(|r| r.get(&name).cloned())
        {
            return Some(f);
        }
        // dentaku 3.5 ships mul.rb but never requires it
        if self.v35() && name == "mul" {
            return None;
        }
        functions::builtins().get(&name).cloned()
    }

    // ------------------------------------------------------------------ AST

    /// Parses an expression (`calculator.ast(expression)`).
    pub fn ast(&self, expression: &str) -> std::result::Result<Arc<Node>, Error> {
        if let Some(node) = self
            .ast_cache
            .lock()
            .ok()
            .and_then(|c| c.get(expression).cloned())
        {
            return Ok(node);
        }
        let aliases = match &self.options.aliases {
            Some(a) => a.clone(),
            None => global_aliases()
                .read()
                .map(|a| a.clone())
                .unwrap_or_default(),
        };
        let tokens = tokenizer::tokenize(
            expression,
            &TokenizeOptions {
                aliases: &aliases,
                raw_date_literals: self.options.raw_date_literals,
                v35: self.v35(),
            },
        )?;
        let lookup = |name: &str| self.lookup_function(name);
        let node = Arc::new(
            Parser::new(tokens, &lookup, self.options.case_sensitive, self.v35()).parse()?,
        );
        if self.options.cache_ast {
            if let Ok(mut cache) = self.ast_cache.lock() {
                cache.insert(expression.to_string(), node.clone());
            }
        }
        Ok(node)
    }

    pub fn clear_cache(&self) {
        if let Ok(mut c) = self.ast_cache.lock() {
            c.clear();
        }
    }

    // --------------------------------------------------------------- memory

    fn standardize_case(&self, key: &str) -> String {
        if self.options.case_sensitive {
            key.to_string()
        } else {
            key.to_lowercase()
        }
    }

    /// `pairs_to_store`: flattens nested hashes (`a.b.c`) and normalizes case.
    fn to_entries(&self, pairs: Vec<(String, Value)>) -> IndexMap<String, Entry> {
        let nested = self.options.nested_data_support
            && pairs.iter().any(|(_, v)| matches!(v, Value::Hash(_)));
        let mut flat: IndexMap<String, Entry> = IndexMap::new();
        for (k, v) in pairs {
            if nested {
                functions::flatten_into(&k, &v, &mut flat);
            } else {
                flat.insert(k, Entry::Value(v));
            }
        }
        flat.into_iter()
            .map(|(k, v)| (self.standardize_case(&k), v))
            .collect()
    }

    /// `calculator.store(hash)`: binds values permanently.
    pub fn store<B: Bindings + ?Sized>(&mut self, data: &B) -> &mut Self {
        let entries = self.to_entries(data.bindings());
        self.memory.extend(entries);
        self
    }

    /// `calculator.store(:key, value)`
    pub fn store_value(&mut self, key: &str, value: impl Into<Value>) -> &mut Self {
        let entries = self.to_entries(vec![(key.to_string(), value.into())]);
        self.memory.extend(entries);
        self
    }

    /// `calculator.store_formula(:key, "formula")`
    pub fn store_formula(
        &mut self,
        key: &str,
        formula: &str,
    ) -> std::result::Result<&mut Self, Error> {
        let node = self.ast(formula)?;
        let key = self.standardize_case(key);
        self.memory.insert(key, Entry::Formula(node));
        Ok(self)
    }

    /// Stored value of a variable (formulas are not evaluated).
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self.memory.get(&self.standardize_case(key)) {
            Some(Entry::Value(v)) => Some(v),
            _ => None,
        }
    }

    pub fn memory(&self) -> &IndexMap<String, Entry> {
        &self.memory
    }

    pub fn clear(&mut self) -> &mut Self {
        self.memory.clear();
        self
    }

    pub fn is_empty(&self) -> bool {
        self.memory.is_empty()
    }

    // ----------------------------------------------------------- evaluation

    fn evaluate_entries(
        &self,
        expression: &str,
        overlay: &IndexMap<String, Entry>,
        strict: bool,
    ) -> Result<Value> {
        let node = self.ast(expression)?;
        let base = Scope::new(&self.memory, strict).with_v35(self.v35());
        let scope = base.child(overlay);
        let unbound = node.dependencies(&scope);
        if !unbound.is_empty() {
            return Err(Error::unbound(unbound));
        }
        node.value(&scope)
    }

    /// `calculator.evaluate!(expression, data)`: raises (returns `Err`) on any problem.
    pub fn evaluate_strict<B: Bindings + ?Sized>(
        &self,
        expression: &str,
        data: &B,
    ) -> std::result::Result<Value, Error> {
        let overlay = self.to_entries(data.bindings());
        self.evaluate_entries(expression, &overlay, true)
    }

    /// Evaluates in permissive mode (like `evaluate`, so e.g. `MAP` turns item
    /// errors into `nil`) but reports the error instead of returning `nil`.
    pub fn try_evaluate<B: Bindings + ?Sized>(
        &self,
        expression: &str,
        data: &B,
    ) -> std::result::Result<Value, Error> {
        let overlay = self.to_entries(data.bindings());
        self.evaluate_entries(expression, &overlay, false)
    }

    /// `calculator.evaluate(expression, data)`: returns `nil` (`Value::Nil`) on errors.
    pub fn evaluate<B: Bindings + ?Sized>(&self, expression: &str, data: &B) -> Value {
        self.evaluate_with(expression, data, |_, _| Value::Nil)
    }

    /// `calculator.evaluate(expression, data) { |expr, error| ... }`
    pub fn evaluate_with<B, F>(&self, expression: &str, data: &B, on_error: F) -> Value
    where
        B: Bindings + ?Sized,
        F: FnOnce(&str, &Error) -> Value,
    {
        let overlay = self.to_entries(data.bindings());
        match self.evaluate_entries(expression, &overlay, false) {
            Ok(v) => v,
            Err(e) => on_error(expression, &e),
        }
    }

    /// Variables the expression still needs (`calculator.dependencies(expr, data)`).
    pub fn dependencies<B: Bindings + ?Sized>(
        &self,
        expression: &str,
        data: &B,
    ) -> std::result::Result<Vec<String>, Error> {
        let node = self.ast(expression)?;
        let overlay = self.to_entries(data.bindings());
        let base = Scope::new(&self.memory, false).with_v35(self.v35());
        let scope = base.child(&overlay);
        Ok(node.dependencies(&scope))
    }

    /// Every identifier referenced, regardless of branching (`calculator.identifiers`).
    pub fn identifiers(&self, expression: &str) -> std::result::Result<Vec<String>, Error> {
        Ok(uniq(self.ast(expression)?.static_dependencies()))
    }

    // -------------------------------------------------------- bulk solving

    /// `calculator.solve(hash)`: evaluates interdependent expressions; failed
    /// ones are reported per key (Ruby returns `:undefined` for them).
    pub fn solve<I, K, V>(
        &self,
        expressions: I,
    ) -> IndexMap<String, std::result::Result<Value, Error>>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let exprs = collect_expressions(expressions);
        match self.solve_impl(&exprs, false) {
            Ok(r) => r,
            Err(e) => exprs
                .keys()
                .map(|k| (k.clone(), Err(e.clone().with_assigned_to(k))))
                .collect(),
        }
    }

    /// `calculator.solve!(hash)`: fails on the first error.
    pub fn solve_strict<I, K, V>(
        &self,
        expressions: I,
    ) -> std::result::Result<IndexMap<String, Value>, Error>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let exprs = collect_expressions(expressions);
        let results = self.solve_impl(&exprs, true)?;
        results
            .into_iter()
            .map(|(k, v)| v.map(|v| (k, v)))
            .collect()
    }

    fn solve_impl(
        &self,
        exprs: &IndexMap<String, String>,
        strict: bool,
    ) -> Result<IndexMap<String, std::result::Result<Value, Error>>> {
        let empty: IndexMap<String, Entry> = IndexMap::new();
        let empty_scope = Scope::new(&empty, false).with_v35(self.v35());

        // parse everything first (a parse error aborts solve! in Ruby)
        let mut asts: IndexMap<String, std::result::Result<Arc<Node>, Error>> = IndexMap::new();
        for (k, v) in exprs {
            let ast = self.ast(v).map_err(|e| e.with_assigned_to(k));
            if strict {
                if let Err(e) = &ast {
                    return Err(e.clone());
                }
            }
            asts.insert(k.clone(), ast);
        }

        // facts: expressions without dependencies
        let mut facts: IndexMap<String, std::result::Result<Value, Error>> = IndexMap::new();
        for (k, ast) in &asts {
            if let Ok(node) = ast {
                if node.dependencies(&empty_scope).is_empty() {
                    let v = node.value(&empty_scope).map_err(|e| e.with_assigned_to(k));
                    if strict {
                        if let Err(e) = &v {
                            return Err(e.clone());
                        }
                    }
                    facts.insert(self.standardize_case(k), v);
                }
            }
        }

        let order = match self.resolve_order(exprs, &asts) {
            Ok(o) => o,
            Err(e) => {
                if strict {
                    return Err(e);
                }
                return Ok(exprs
                    .keys()
                    .map(|k| (k.clone(), Err(e.clone().with_assigned_to(k))))
                    .collect());
            }
        };

        let mut results: IndexMap<String, std::result::Result<Value, Error>> = IndexMap::new();
        for var in order {
            let expr = match exprs.get(&var) {
                Some(e) => e,
                None => continue,
            };
            let normalized = self.standardize_case(&var);
            let result = if let Some(f) = facts.get(&normalized) {
                f.clone()
            } else if let Some(Err(e)) = asts.get(&var) {
                Err(e.clone())
            } else {
                let mut overlay: IndexMap<String, Entry> = IndexMap::new();
                for (k, v) in &facts {
                    if let Ok(v) = v {
                        overlay.insert(k.clone(), Entry::Value(v.clone()));
                    }
                }
                let solved: Vec<(String, Value)> = results
                    .iter()
                    .filter_map(|(k, v): (&String, &std::result::Result<Value, Error>)| {
                        v.as_ref().ok().map(|v| (k.clone(), v.clone()))
                    })
                    .collect();
                overlay.extend(self.to_entries(solved));
                self.evaluate_entries(expr, &overlay, strict)
                    .map_err(|e| e.with_assigned_to(&var))
            };
            let result = match result {
                Err(e) if strict => return Err(e),
                Err(e) => match self.memory.get(&normalized) {
                    Some(Entry::Value(v)) => Ok(v.clone()),
                    _ => Err(e),
                },
                ok => ok,
            };
            results.insert(var, result);
        }

        Ok(exprs
            .keys()
            .map(|k| {
                let r = results.get(k).cloned().unwrap_or_else(|| {
                    Err(
                        Error::new(ErrorKind::Custom, format!("{} could not be solved", k))
                            .with_assigned_to(k),
                    )
                });
                (k.clone(), r)
            })
            .collect())
    }

    /// `BulkExpressionSolver#variables_in_resolve_order`
    fn resolve_order(
        &self,
        exprs: &IndexMap<String, String>,
        asts: &IndexMap<String, std::result::Result<Arc<Node>, Error>>,
    ) -> Result<Vec<String>> {
        let empty: IndexMap<String, Entry> = IndexMap::new();
        let memory_scope = Scope::new(&self.memory, false).with_v35(self.v35());
        let empty_scope = Scope::new(&empty, false).with_v35(self.v35());
        let deps_of = |var: &str, scope: &Scope<'_>| -> Vec<String> {
            match asts.get(var) {
                Some(Ok(node)) => node.dependencies(scope),
                _ => Vec::new(),
            }
        };

        // dependency graph (against the stored memory)
        let mut graph: IndexMap<String, Vec<String>> = exprs
            .keys()
            .map(|k| (k.clone(), deps_of(k, &memory_scope)))
            .collect();
        let snapshot: Vec<Vec<String>> = graph.values().cloned().collect();
        for deps in snapshot {
            for d in deps {
                if !graph.contains_key(&d) {
                    self.add_memory_dependencies(&mut graph, &d);
                }
            }
        }

        // dependencies hidden by short-circuiting against memory
        let keys: Vec<String> = exprs.keys().map(|k| self.standardize_case(k)).collect();
        let mut hidden: IndexMap<String, Vec<String>> = IndexMap::new();
        for var in exprs.keys() {
            let own = self.standardize_case(var);
            let visible: Vec<String> = graph
                .get(var)
                .map(|d| d.iter().map(|x| self.standardize_case(x)).collect())
                .unwrap_or_default();
            let all: Vec<String> = deps_of(var, &empty_scope)
                .iter()
                .map(|x| self.standardize_case(x))
                .collect();
            let extra: Vec<String> = uniq(all)
                .into_iter()
                .filter(|d| keys.contains(d) && !visible.contains(d) && *d != own)
                .collect();
            hidden.insert(var.clone(), extra);
        }

        let final_graph = if hidden.values().all(|h| h.is_empty()) {
            graph
        } else {
            let mut with_hidden = graph.clone();
            for (var, extra) in &hidden {
                with_hidden
                    .entry(var.clone())
                    .or_default()
                    .extend(extra.iter().cloned());
            }
            let mut cycle_of: HashMap<String, usize> = HashMap::new();
            for (i, cycle) in self.cycles(&with_hidden).into_iter().enumerate() {
                for name in cycle {
                    cycle_of.insert(name, i);
                }
            }
            let mut merged = graph.clone();
            for (var, extra) in &hidden {
                let cycle = cycle_of.get(&self.standardize_case(var)).copied();
                let kept: Vec<String> = extra
                    .iter()
                    .filter(|e| !(cycle.is_some() && cycle_of.get(*e).copied() == cycle))
                    .cloned()
                    .collect();
                merged.entry(var.clone()).or_default().extend(kept);
            }
            merged
        };

        self.tsort(&final_graph)
    }

    fn add_memory_dependencies(&self, graph: &mut IndexMap<String, Vec<String>>, variable: &str) {
        if let Some(Entry::Formula(node)) = self.memory.get(variable) {
            let empty: IndexMap<String, Entry> = IndexMap::new();
            let deps = node.dependencies(&Scope::new(&empty, false).with_v35(self.v35()));
            graph.insert(variable.to_string(), deps.clone());
            for d in deps {
                if !graph.contains_key(&d) {
                    self.add_memory_dependencies(graph, &d);
                }
            }
        }
    }

    fn normalized_graph(
        &self,
        graph: &IndexMap<String, Vec<String>>,
    ) -> IndexMap<String, Vec<String>> {
        graph
            .iter()
            .map(|(k, v)| {
                (
                    self.standardize_case(k),
                    v.iter().map(|d| self.standardize_case(d)).collect(),
                )
            })
            .collect()
    }

    /// `DependencyResolver.cycles`
    fn cycles(&self, graph: &IndexMap<String, Vec<String>>) -> Vec<Vec<String>> {
        let g = self.normalized_graph(graph);
        strongly_connected_components(&g)
            .into_iter()
            .filter(|c| c.len() > 1 || g.get(&c[0]).is_some_and(|d| d.contains(&c[0])))
            .collect()
    }

    /// `DependencyResolver.find_resolve_order` (Ruby's `TSort#tsort`)
    fn tsort(&self, graph: &IndexMap<String, Vec<String>>) -> Result<Vec<String>> {
        let key_mapping: HashMap<String, String> = graph
            .keys()
            .map(|k| (self.standardize_case(k), k.clone()))
            .collect();
        let g = self.normalized_graph(graph);
        let mut order = Vec::new();
        for component in strongly_connected_components(&g) {
            if component.len() != 1 {
                return Err(Error::new(
                    ErrorKind::Cyclic,
                    format!("topological sort failed: {:?}", component),
                ));
            }
            let k = &component[0];
            order.push(key_mapping.get(k).cloned().unwrap_or_else(|| k.clone()));
        }
        Ok(order)
    }
}

fn collect_expressions<I, K, V>(expressions: I) -> IndexMap<String, String>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    expressions
        .into_iter()
        .map(|(k, v)| (k.as_ref().to_string(), v.as_ref().to_string()))
        .collect()
}

/// Tarjan's algorithm, yielding components in the same order as Ruby's TSort.
fn strongly_connected_components(graph: &IndexMap<String, Vec<String>>) -> Vec<Vec<String>> {
    struct State<'g> {
        graph: &'g IndexMap<String, Vec<String>>,
        index: HashMap<String, usize>,
        low: HashMap<String, usize>,
        on_stack: HashSet<String>,
        stack: Vec<String>,
        counter: usize,
        out: Vec<Vec<String>>,
    }

    fn visit(s: &mut State<'_>, v: &str) {
        s.index.insert(v.to_string(), s.counter);
        s.low.insert(v.to_string(), s.counter);
        s.counter += 1;
        s.stack.push(v.to_string());
        s.on_stack.insert(v.to_string());
        let children: Vec<String> = s.graph.get(v).cloned().unwrap_or_default();
        for w in children {
            if !s.index.contains_key(&w) {
                visit(s, &w);
                let lw = s.low[&w];
                let lv = s.low.get_mut(v).expect("visited");
                *lv = (*lv).min(lw);
            } else if s.on_stack.contains(&w) {
                let iw = s.index[&w];
                let lv = s.low.get_mut(v).expect("visited");
                *lv = (*lv).min(iw);
            }
        }
        if s.low[v] == s.index[v] {
            let pos = s.stack.iter().rposition(|x| x == v).expect("on stack");
            let component: Vec<String> = s.stack.split_off(pos);
            for c in &component {
                s.on_stack.remove(c);
            }
            s.out.push(component);
        }
    }

    let mut state = State {
        graph,
        index: HashMap::new(),
        low: HashMap::new(),
        on_stack: HashSet::new(),
        stack: Vec::new(),
        counter: 0,
        out: Vec::new(),
    };
    for node in graph.keys() {
        if !state.index.contains_key(node) {
            visit(&mut state, node);
        }
    }
    state.out
}
