use super::*;

/// SQL numeric aggregates. Sum and Avg also accept bigint through add_i64.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Aggregate {
    Sum,
    Avg,
    VarPop,
    VarSamp,
    StddevPop,
    StddevSamp,
}

/// Mergeable state for one aggregate. The executor skips NULLs. Keeping
/// exact sums and squares lets partitions merge in any order, including
/// when cancellation would lose every useful digit of a rounded sum.
#[derive(Clone, Debug)]
pub struct Accumulator {
    op: Aggregate,
    count: i64,
    sum: Numeric,
    squares: Numeric,
}

impl Accumulator {
    /// Start empty. Sum and Avg skip the sum of squares entirely.
    pub fn new(op: Aggregate) -> Self {
        Self { op, count: 0, sum: Numeric::zero(0), squares: Numeric::zero(0) }
    }

    /// Add one non-NULL input.
    pub fn add(&mut self, value: &Numeric) -> Result<(), SqlError> {
        self.count = self.count.checked_add(1).ok_or_else(overflow)?;
        self.sum = self.sum.sum(value);
        if !matches!(self.op, Aggregate::Sum | Aggregate::Avg) {
            self.squares = self.squares.sum(&value.product(value));
        }
        Ok(())
    }

    /// Bigint input never overflows a bigint running total.
    pub fn add_i64(&mut self, value: i64) -> Result<(), SqlError> {
        self.add(&Numeric::from_i64(value))
    }

    /// Combine partial states without consuming either partition.
    pub fn merge(&mut self, rhs: &Self) -> Result<(), SqlError> {
        if self.op != rhs.op {
            return Err(error("22023", "cannot merge different numeric aggregates"));
        }
        self.count = self.count.checked_add(rhs.count).ok_or_else(overflow)?;
        self.sum = self.sum.sum(&rhs.sum);
        self.squares = self.squares.sum(&rhs.squares);
        Ok(())
    }

    /// SQL NULL for no rows, or fewer than two for sample statistics.
    pub fn finish(&self) -> Result<Option<Numeric>, SqlError> {
        use Aggregate::*;
        let sample = matches!(self.op, VarSamp | StddevSamp);
        if self.count == 0 || (sample && self.count < 2) {
            return Ok(None);
        }
        let n = Numeric::from_i64(self.count);
        match self.op {
            Sum => return self.sum.clone().checked().map(Some),
            Avg => return self.sum.div(&n).map(Some),
            _ => {}
        }
        if !self.sum.is_finite() {
            return Ok(Some(Numeric::empty(Nan)));
        }
        let top = self.squares.product(&n).sum(&self.sum.product(&self.sum).neg());
        if top.is_zero() {
            return Ok(Some(Numeric::zero(0)));
        }
        let bottom = if sample { n.product(&Numeric::from_i64(self.count - 1)) } else { n.product(&n) };
        let places = top.div_scale(&bottom);
        let variance = top.quotient(&bottom, places, true)?;
        if matches!(self.op, StddevPop | StddevSamp) {
            variance.root(places)?.checked().map(Some)
        } else {
            variance.checked().map(Some)
        }
    }
}
