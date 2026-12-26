//! PostgreSQL's choice of operators, functions and implicit casts, on type
//! OIDs. The text of a stored definition shows the casts that this choice
//! led to, also where the engine itself gets by without them.

use super::*;
use syscat::signatures::{CASTS,FUNCTIONS,OPERATORS};

pub(crate) const UNKNOWN: u32 = 705;
pub(crate) const RECORD: u32 = 2249;
pub(crate) const TEXT: u32 = 25;
const ANY: u32 = 2276;
/// Each range type with its element and its multirange.
const RANGES: [(u32,u32,u32);6] = [(3904,23,4451),(3906,1700,4532),(3908,1114,4533),(3910,1184,4534),(3912,1082,4535),(3926,20,4536)];

/// How one type becomes another.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum How { Function, Relabel, Text, Array, Domain }

/// A function or an operator as resolution found it.
#[derive(Clone)]
pub(crate) struct Found {
    /// What each argument has to be: `UNKNOWN` for one that stays as it is.
    pub args: Vec<u32>,
    pub result: u32,
    pub aggregate: bool,
    pub window: bool,
    /// Where the arguments that make up a variadic array begin.
    pub pack: Option<usize>,
}

struct Candidate { args: Vec<u32>, result: u32, flags: String, packed: bool, pack: Option<usize> }

/// The type OID that PostgreSQL has for a value of the engine.
pub(crate) fn oid(ty: Type) -> u32 {
    match ty {
        // The array of a type that the catalog made follows it.
        Type::Array(n) if n >= 16384 => n.saturating_add(1),
        t => t.oid(),
    }
}

/// The engine's type behind an OID that PostgreSQL's text form suffices for.
pub(crate) fn plain(oid: u32) -> Option<Type> {
    if oid == 26 { return Some(Type::Int8); }
    Type::scalar(oid).or_else(|| Type::extended(oid))
        .or_else(|| added().into_iter().map(Type::array).find(|t| t.oid() == oid))
}

fn line(data: &'static str, key: &str) -> Option<&'static str> {
    data.lines().find_map(|l| l.split_once(' ').filter(|(k,_)| *k == key).map(|(_,rest)| rest))
}

/// Whether PostgreSQL has an operator of its own for exactly these types.
pub(crate) fn has_operator(symbol: &str, left: Option<Type>, right: Type) -> bool {
    let types = format!("{},{},",left.map_or(0,oid),oid(right));
    line(OPERATORS,symbol).map_or(false,|rest| rest.split(' ').any(|word| word.starts_with(&types)))
}

/// The types that extensions add, which the table of built-in ones has not.
fn added() -> [Type;5] { [Type::Citext,Type::Hstore,Type::Ltree,Type::Lquery,Type::Ltxtquery] }

fn number(s: &str) -> u32 { s.parse().unwrap_or(0) }

fn field(oid: u32, n: usize) -> Option<&'static str> { builtin::fields(metadata::TYPES,oid)?.split('|').nth(n) }

impl Engine {
    /// The type under a domain, and the modifier that the domain gives it.
    pub(super) fn under(&self, oid: u32) -> (u32,i32) {
        match self.objects.types.get(&oid).map(|t| &t.kind) {
            Some(named::Data::Domain(d)) => (resolve::oid(d.ty),bind::typmod_of(d.ty,d.modifier)),
            _ => (oid,-1),
        }
    }

    pub(super) fn is_domain(&self, oid: u32) -> bool {
        matches!(self.objects.types.get(&oid).map(|t| &t.kind),Some(named::Data::Domain(_)))
    }

    /// The element type of an array type, or 0.
    pub(super) fn element_of(&self, oid: u32) -> u32 {
        if oid > 16384 && !self.objects.types.contains_key(&oid) {
            let id = oid.saturating_sub(1);
            return if self.objects.types.contains_key(&id) { id } else { 0 };
        }
        match field(oid,4) {
            Some("A") => field(oid,5).map_or(0,number),
            Some(_) => 0,
            None if self.objects.types.contains_key(&types::element_oid(oid)) => types::element_oid(oid),
            None => added().into_iter().find(|t| t.array().oid() == oid).map_or(0,Type::oid),
        }
    }

    /// The array type over a type, or 0.
    pub(super) fn array_over(&self, oid: u32) -> u32 {
        if self.objects.types.contains_key(&oid) { return types::array_oid(oid); }
        field(oid,6).map(number).or_else(|| added().into_iter().find(|t| t.oid() == oid).map(|t| t.array().oid())).unwrap_or(0)
    }

    fn category(&self, oid: u32) -> char {
        let oid = self.under(oid).0;
        match self.objects.types.get(&oid).map(|t| &t.kind) {
            Some(named::Data::Enum(_)) => 'E',
            Some(_) => 'C',
            None if self.element_of(oid) != 0 => 'A',
            None if oid == UNKNOWN => 'X',
            None if oid == Type::Citext.oid() => 'S',
            None => field(oid,4).and_then(|c| c.chars().next()).unwrap_or('U'),
        }
    }

    /// How a cast from one type to the other works, and if it's implicit.
    pub(super) fn pathway(&self, from: u32, to: u32) -> Option<(How,bool)> {
        let (a,b) = (self.under(from).0,self.under(to).0);
        if a == b { return Some((How::Relabel,true)); }
        if let Some(found) = citext_cast(a,b) { return Some(found); }
        if let Some(rest) = line(CASTS,&a.to_string()) {
            for word in rest.split(' ') {
                let Some(how) = word.chars().last() else { continue; };
                if word.strip_suffix(how).map_or(0,number) != b { continue; }
                let found = match how.to_ascii_lowercase() { 'f' => How::Function, 'b' => How::Relabel, _ => How::Text };
                return Some((found,how.is_ascii_lowercase()));
            }
        }
        let (x,y) = (self.element_of(a),self.element_of(b));
        if x != 0 && y != 0 { return self.pathway(x,y).map(|(how,free)| (if how == How::Relabel { how } else { How::Array },free)); }
        if a == RECORD || b == RECORD { return (self.category(a) == 'C').then_some((How::Relabel,true)); }
        // Anything can be written as text and read from it.
        (self.category(a) == 'S' || self.category(b) == 'S').then_some((How::Text,false))
    }

    /// Whether an argument of a type fits a declared one without a cast that
    /// the user has to write.
    fn accepts(&self, from: u32, to: u32) -> bool {
        if from == to || from == UNKNOWN || to == ANY { return true; }
        let base = self.under(from).0;
        match to {
            2283 | 5077 => true,
            2776 | 5079 => self.element_of(base) == 0,
            2277 | 5078 => self.element_of(base) != 0,
            3500 => self.category(base) == 'E',
            3831 | 5080 => RANGES.iter().any(|r| r.0 == base),
            4537 | 4538 => RANGES.iter().any(|r| r.2 == base),
            _ => self.pathway(from,to).map_or(false,|p| p.1),
        }
    }

    /// PostgreSQL's `func_select_candidate`.
    fn favourite(&self, input: &[u32], mut list: Vec<Candidate>) -> Option<Candidate> {
        let base: Vec<u32> = input.iter().map(|&t| self.under(t).0).collect();
        let keep = |list: Vec<Candidate>, score: &dyn Fn(&Candidate) -> usize| -> Vec<Candidate> {
            let scores: Vec<usize> = list.iter().map(|c| score(c)).collect();
            let best = scores.iter().copied().max().unwrap_or(0);
            list.into_iter().zip(scores).filter(|(_,s)| *s == best).map(|(c,_)| c).collect()
        };
        list = keep(list,&|c| c.args.iter().zip(&base).filter(|(a,b)| a == b && **b != UNKNOWN).count());
        if list.len() < 2 { return list.pop(); }
        list = keep(list,&|c| c.args.iter().zip(&base).filter(|(a,b)| **b != UNKNOWN &&
            (a == b || PREFERRED.contains(a) && self.category(**a) == self.category(**b))).count());
        if list.len() < 2 { return list.pop(); }
        let unknowns = base.iter().filter(|b| **b == UNKNOWN).count();
        if unknowns == 0 { return None; }
        // What the candidates agree on for each unknown argument.
        let mut agreed = true;
        let mut wanted = Vec::new();
        for (n,b) in base.iter().enumerate() {
            if *b != UNKNOWN { wanted.push(None); continue; }
            let of: Vec<(char,bool)> = list.iter().filter_map(|c| c.args.get(n)).map(|&a| (self.category(a),PREFERRED.contains(&a))).collect();
            let kind = if of.iter().any(|c| c.0 == 'S') { 'S' } else { of.first().map_or('X',|c| c.0) };
            if kind != 'S' && of.iter().any(|c| c.0 != kind) { agreed = false; break; }
            wanted.push(Some((kind,of.iter().any(|c| c.0 == kind && c.1))));
        }
        if agreed {
            let fits = |c: &Candidate| c.args.iter().zip(&wanted).all(|(&a,w)| match w {
                Some((kind,preferred)) => self.category(a) == *kind && (!preferred || PREFERRED.contains(&a)),
                None => true,
            });
            if list.iter().any(|c| fits(c)) { list.retain(|c| fits(c)); }
            if list.len() < 2 { return list.pop(); }
        }
        // Take the unknown arguments for the one type that the others have.
        let mut known = base.iter().copied().filter(|b| *b != UNKNOWN);
        let first = known.next()?;
        if known.any(|b| b != first) { return None; }
        list.retain(|c| c.args.iter().all(|&a| self.accepts(first,a)));
        if list.len() == 1 { list.pop() } else { None }
    }

    /// Replace the polymorphic types of a candidate by those of a call.
    fn concrete(&self, c: Candidate, input: &[u32]) -> Option<Found> {
        let mut element = 0;
        let mut common: Vec<u32> = Vec::new();
        for (&a,&given) in c.args.iter().zip(input) {
            if given == UNKNOWN { continue; }
            let base = self.under(given).0;
            let inner = match a {
                2283 | 2776 | 3500 | 5077 | 5079 => given,
                2277 | 5078 => self.element_of(base),
                3831 | 5080 => RANGES.iter().find(|r| r.0 == base)?.1,
                4537 | 4538 => RANGES.iter().find(|r| r.2 == base)?.1,
                _ => continue,
            };
            if inner == 0 { return None; }
            if matches!(a,5077..=5080 | 4538) { common.push(inner); }
            else if element == 0 { element = inner; }
            else if element != inner { return None; }
        }
        let shared = if common.is_empty() { TEXT } else { self.common(&common)? };
        let real = |t: u32| -> Option<u32> {
            let e = if matches!(t,5077..=5080 | 4538) { shared } else { element };
            if matches!(t,2283 | 2776 | 3500 | 2277 | 3831 | 4537) && e == 0 { return None; }
            Some(match t {
                2283 | 2776 | 3500 | 5077 | 5079 => e,
                2277 | 5078 => self.array_over(e),
                3831 | 5080 => RANGES.iter().find(|r| r.1 == e)?.0,
                4537 | 4538 => RANGES.iter().find(|r| r.1 == e)?.2,
                t => t,
            })
        };
        let args = c.args.iter().zip(input).map(|(&a,&given)| if a == ANY { Some(given) } else { real(a) }).collect::<Option<Vec<_>>>()?;
        Some(Found { args,result: real(c.result)?,aggregate: c.flags.contains('a'),window: c.flags.contains('w'),pack: c.pack })
    }

    fn choose(&self, input: &[u32], mut list: Vec<Candidate>) -> Option<Found> {
        if let Some(n) = list.iter().position(|c| !c.packed && c.args == input) { return self.concrete(list.swap_remove(n),input); }
        list.retain(|c| c.args.iter().zip(input).all(|(&a,&t)| self.accepts(t,a)));
        // The array form of a variadic function only stands in for others.
        if list.iter().any(|c| !c.packed) { list.retain(|c| !c.packed); }
        let best = if list.len() < 2 { list.pop()? } else { self.favourite(input,list)? };
        self.concrete(best,input)
    }

    /// The built-in operator for operands of these types; a prefix operator
    /// has no left one.
    pub(super) fn builtin_operator(&self, symbol: &str, left: Option<u32>, right: u32) -> Option<Found> {
        let mut list = Vec::new();
        for word in line(OPERATORS,symbol)?.split(' ') {
            let mut part = word.split(',').map(number);
            let (l,r,result) = (part.next()?,part.next()?,part.next()?);
            if (l != 0) != left.is_some() { continue; }
            let args = if left.is_some() { vec![l,r] } else { vec![r] };
            list.push(Candidate { args,result,flags: String::new(),packed: false,pack: None });
        }
        let Some(l) = left else { return self.choose(&[right],list); };
        let (a,b) = match (l,right) { (UNKNOWN,r) => (r,r), (l,UNKNOWN) => (l,l), both => both };
        let mut exact = list.iter().position(|c| c.args == [a,b]);
        if exact.is_none() && (l == UNKNOWN || right == UNKNOWN) {
            let base = self.under(a).0;
            exact = list.iter().position(|c| c.args == [base,base]);
        }
        if let Some(n) = exact { return self.concrete(list.swap_remove(n),&[a,b]); }
        self.choose(&[l,right],list)
    }

    /// The built-in function for arguments of these types.
    pub(super) fn builtin_function(&self, name: &str, input: &[u32]) -> Option<Found> {
        let mut list = Vec::new();
        for word in line(FUNCTIONS,name)?.split(' ') {
            let (args,rest) = word.split_once(':')?;
            let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
            let (result,flags) = rest.split_at_checked(digits)?;
            let mut args: Vec<u32> = if args.is_empty() { Vec::new() } else { args.split(',').map(number).collect() };
            let optional = flags.bytes().find(|b| b.is_ascii_digit()).map_or(0,|b| usize::from(b.saturating_sub(b'0')));
            let (mut packed,mut pack) = (false,None);
            if flags.contains('v') && input.len() >= args.len() {
                let last = args.pop()?;
                let each = match last { ANY => ANY, 2277 => 2283, 5078 => 5077, t => self.element_of(t) };
                let fixed = args.len();
                while args.len() < input.len() { args.push(each); }
                packed = true;
                if last != ANY { pack = Some(fixed); }
            }
            if input.len() > args.len() || input.len().saturating_add(optional) < args.len() { continue; }
            args.truncate(input.len());
            list.push(Candidate { args,result: number(result),flags: flags.to_string(),packed,pack });
        }
        self.choose(input,list)
    }

    /// PostgreSQL's `select_common_type`.
    pub(super) fn common(&self, types: &[u32]) -> Option<u32> {
        let first = *types.first()?;
        if first != UNKNOWN && types.iter().all(|t| *t == first) { return Some(first); }
        let mut best = self.under(first).0;
        for t in types.iter().skip(1) {
            let t = self.under(*t).0;
            if t == UNKNOWN || t == best { continue; }
            if best == UNKNOWN { best = t; continue; }
            if self.category(t) != self.category(best) { return None; }
            let free = |a,b| self.pathway(a,b).map_or(false,|p| p.1);
            if !PREFERRED.contains(&best) && free(best,t) && !free(t,best) { best = t; }
        }
        Some(if best == UNKNOWN { TEXT } else { best })
    }
}

/// The casts that come with citext.
fn citext_cast(from: u32, to: u32) -> Option<(How,bool)> {
    let citext = Type::Citext.oid();
    match (from,to) {
        (f,TEXT | 1043) if f == citext => Some((How::Relabel,true)),
        (f,1042) if f == citext => Some((How::Relabel,false)),
        (TEXT | 1043,t) if t == citext => Some((How::Relabel,false)),
        (16 | 869 | 1042,t) if t == citext => Some((How::Function,false)),
        _ => None,
    }
}

/// The types that PostgreSQL prefers within their categories.
const PREFERRED: [u32;8] = [16,25,26,701,869,1184,1186,1562];

