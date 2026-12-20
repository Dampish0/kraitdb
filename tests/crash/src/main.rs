//! A deterministic bank. Every 256th commit starts a new history heap
//! with 2048 transfers. A replacement marker exercises delete and slot reuse.
use std::io::Write;
use store::{Options, Store, Tid, Txn};
use types::{SqlError, Value};

const PERIOD: i64 = 256;
const EXTRA: i64 = 2047;
const TOTAL: i64 = 20000;

fn bad() -> SqlError {
    SqlError::new("XX001", "crashload invariant failed".to_string())
}

fn row(a: i64, b: i64) -> Vec<Value> {
    vec![Value::Int8(a), Value::Int8(b)]
}

fn pair(values: &[Value]) -> Result<(i64, i64), SqlError> {
    match values {
        [Value::Int8(a), Value::Int8(b)] => Ok((*a, *b)),
        _ => Err(bad()),
    }
}

// Bound all derived transfer numbers, including a corrupt on-disk sequence.
fn transfers(seq: i64) -> Result<i64, SqlError> {
    if seq < 0 || seq > i64::MAX / 16 {
        return Err(bad());
    }
    Ok(seq + (seq / PERIOD) * EXTRA)
}

fn balance(i: i64) -> i64 {
    10000 + i % 97
}

fn delta(i: i64) -> i64 {
    balance(i) - balance(i - 1)
}

fn mix(hash: u64, n: i64) -> u64 {
    (hash ^ n as u64).wrapping_mul(1099511628211)
}

struct Bank {
    accounts: u32,
    history: u32,
    left: Tid,
    right: Tid,
    marker: Tid,
    seq: i64,
    hash: u64,
}

impl Bank {
    fn empty() -> Bank {
        Bank { accounts: 0, history: 0, left: (0, 0), right: (0, 0), marker: (0, 0), seq: 0, hash: 0 }
    }

    fn checksum(&self) -> Result<u64, SqlError> {
        if self.seq == 0 { return Ok(0); }
        let left = balance(transfers(self.seq)?);
        Ok(mix(mix(mix(self.hash, self.seq), left), TOTAL - left))
    }

    fn print(&self, label: &str) -> Result<(), SqlError> {
        let mut out = std::io::stdout();
        writeln!(out, "{} {} {}", label, self.seq, self.checksum()?)
            .and_then(|_| out.flush()).map_err(|e| SqlError::new("58030", e.to_string()))
    }

    fn remember(&self, tx: &mut Txn) -> Result<(), SqlError> {
        let mut bytes = self.accounts.to_le_bytes().to_vec();
        bytes.extend_from_slice(&self.history.to_le_bytes());
        tx.catalog_put(1, &bytes)
    }

    fn load(tx: &Txn) -> Result<Bank, SqlError> {
        let mut bank = Bank::empty();
        let catalog = tx.catalog_scan()?;
        match catalog.as_slice() {
            [] => return Ok(bank),
            [(1, bytes)] => match bytes.as_slice() {
                [a,b,c,d,e,f,g,h] => {
                    bank.accounts = u32::from_le_bytes([*a,*b,*c,*d]);
                    bank.history = u32::from_le_bytes([*e,*f,*g,*h]);
                }
                _ => return Err(bad()),
            },
            _ => return Err(bad()),
        }
        let mut left = None;
        let mut right = None;
        for (tid, values) in tx.scan(bank.accounts)? {
            match pair(&values)? {
                (1, n) if left.is_none() => { bank.left = tid; left = Some(n); }
                (2, n) if right.is_none() => { bank.right = tid; right = Some(n); }
                (3, n) if bank.seq == 0 && n > 0 => { bank.marker = tid; bank.seq = n; }
                _ => return Err(bad()),
            }
        }
        let end = transfers(bank.seq)?;
        if end == 0 || left != Some(balance(end)) || right != Some(TOTAL - balance(end)) {
            return Err(bad());
        }
        let epoch = bank.seq / PERIOD * PERIOD;
        let mut last = transfers((epoch - 1).max(0))?;
        let mut sum = balance(last);
        for (_, values) in tx.scan(bank.history)? {
            if last >= end { return Err(bad()); }
            last += 1;
            let (i, amount) = pair(&values)?;
            if i != last || amount != delta(i) { return Err(bad()); }
            sum += amount;
            bank.hash = mix(mix(bank.hash, i), amount);
        }
        if last != end || Some(sum) != left { return Err(bad()); }
        Ok(bank)
    }

    fn advance(&mut self, store: &Store, tx: &mut Txn) -> Result<(), SqlError> {
        let old = transfers(self.seq)?;
        self.seq += 1;
        let end = transfers(self.seq)?;
        if self.seq == 1 {
            self.accounts = tx.create_relation()?;
            self.history = tx.create_relation()?;
            self.left = tx.insert(self.accounts, &row(1, 10000))?;
            self.right = tx.insert(self.accounts, &row(2, 10000))?;
            self.remember(tx)?;
        } else {
            tx.delete(self.accounts, self.marker)?;
        }
        if self.seq % PERIOD == 0 {
            tx.drop_relation(self.history)?;
            self.history = tx.create_relation()?;
            self.remember(tx)?;
            self.hash = 0;
        }
        self.marker = tx.insert(self.accounts, &row(3, self.seq))?;
        self.left = tx.update(self.accounts, self.left, &row(1, balance(end)))?;
        for i in old + 1..=end {
            tx.insert(self.history, &row(i, delta(i)))?;
            self.hash = mix(mix(self.hash, i), delta(i));
            if i == old + 1024 { store.checkpoint()?; }
        }
        self.right = tx.update(self.accounts, self.right, &row(2, TOTAL - balance(end)))?;
        Ok(())
    }
}

fn run() -> Result<(), SqlError> {
    let mut args = std::env::args().skip(1);
    let dir = args.next().ok_or_else(bad)?;
    let mut options = Options::default();
    let mut verify = false;
    for arg in args {
        match arg.as_str() {
            "--verify" => verify = true,
            "--tiny" => {
                options.frames = 2;
                options.segment_size = 16384;
                options.checkpoint_bytes = 131072;
            }
            _ => return Err(bad()),
        }
    }
    let store = Store::open(&dir, options)?;
    let mut read = store.begin()?;
    let mut bank = Bank::load(&read)?;
    read.abort()?;
    if verify {
        bank.print("STATE")?;
        return store.close();
    }
    loop {
        if bank.seq > 0 && bank.seq % 13 == 0 {
            let mut abort = store.begin()?;
            abort.update(bank.accounts, bank.left, &row(1, -999))?;
            abort.delete(bank.accounts, bank.marker)?;
            abort.insert(bank.history, &row(-1, -1))?;
            abort.abort()?;
        }
        let mut tx = store.begin()?;
        bank.advance(&store, &mut tx)?;
        bank.print("PLAN")?;
        tx.commit()?;
        bank.print("ACK")?;
        if bank.seq % 97 == 0 { store.checkpoint()?; }
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("crashload {} {}", e.code, e.message);
        std::process::exit(1);
    }
}
