-- setup
drop schema if exists nested_operands cascade; create schema nested_operands; set search_path = nested_operands, public;
create table t (a int, b text, z int);
insert into t values (1, 'one', 0), (2, 'two', 1), (3, 'three', 2);
create sequence s;
create function noisy(x int) returns int language plpgsql as $$ begin raise notice 'called %', x; return x; end $$;
create function row_of(x int) returns t language sql as $$ select $1, 'one'::text, 0 $$;
-- An operand is evaluated once.
select nullif(nextval('s'), 50), nullif(nextval('s'), 50);
select currval('s');
select case nextval('s') when 100 then 'a' when 3 then 'b' when 4 then 'c' else 'd' end;
select nextval('s') in (100, 200, 4), currval('s');
select nextval('s') not in (100, 200, 300), currval('s');
select case noisy(2) when 1 then 'one' when 2 then 'two' when 3 then 'three' end;
select noisy(5) in (1, 2, 3);
select nullif(noisy(1), noisy(2)), nullif(noisy(1), noisy(1)), nullif(null::int, noisy(1));
select a, case noisy(a) when 3 then 'x' when 2 then 'y' end from t order by a;
select a from t where noisy(a) in (1, 3) order by a;
-- What isn't needed isn't evaluated.
select a, (select max(u.a) from t u where u.a <= t.a) between 3 and 10 / z from t where a <> 1 order by a;
select a, (select max(u.a) from t u where u.a <= t.a) in (1, 10 / z) from t order by a;
select case (select 1) when 1 then 'yes' when 1 / (select 0) then 'no' end;
-- Sub-queries, rows, NULLs and other types as operands
select a, (select b from t u where u.a = t.a) in ('one', 'three'), (select b from t u where u.a = t.a) not in ('one', null) from t order by a;
select a, (select u.a from t u where u.a = t.a + 1) between 2 and 2, (select u.a from t u where u.a = t.a + 1) not between 2 and 2 from t order by a;
select a, 2 between symmetric (select 3) and (select u.a from t u where u.a = t.a), (select 2) between symmetric 3 and 1 from t order by a;
select ((select 1), (select 2)) in ((1, 1), (1, 2)), ((select 1), (select 2)) between (1, 1) and (1, 3), ((select 1), nextval('s') is null) in ((2, true), (1, false));
select (select null::int) in (1, 2), (select null::int) between 1 and 2, case (select null::int) when null then 1 when 2 then 2 else 3 end;
select case (select 1.0) when 1 then 'int' when 2 then 'two' end, case (select 'abc'::varchar) when 'abd' then 1 when 'abc' then 2 end;
select pg_typeof(case (select 1) when 1 then 'pg_class'::regclass when 2 then 't'::regclass end);
select case (select 1) when 1 then 't'::regclass when 2 then 'pg_class'::regclass end;
select sum(a) in (5, 6), sum(a) between 1 and (select 6), case sum(a) when 5 then 'five' when 6 then 'six' end from t;
select a % 2 as odd, count(*) from t group by case (select a % 2) when 0 then 'e' when 1 then 'o' end, a % 2 order by 1;
select a, case when (case (select a) when 1 then 1 when 2 then 5 end) in (1, 5) then 'in' else 'out' end from t order by a;
select a from t where (select a) in (1, 2) and a between 2 and 3 order by a;
select row_of(a) in (row(1, 'one'::text, 0)::t, row(3, 'one'::text, 0)::t) from t order by a;
select a, b from t where row_of(a) = row(2, 'one'::text, 0)::t;
create view v as select a, case (select a) when 1 then 'x' when 2 then 'y' end as c, (select a) in (1, 2) as i, nullif(a, 2) as n from t;
select * from v order by a;
select pg_get_viewdef('v', true);
-- Nesting
select nullif(nullif(nullif(nullif(nullif(nullif(nullif(nullif(nullif(nullif(nullif(nullif(nullif(nullif(nullif(nullif(nullif(nullif(nullif(nullif(1, 2), 2), 2), 2), 2), 2), 2), 2), 2), 2), 2), 2), 2), 2), 2), 2), 2), 2), 2), 2);
select nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, nullif(3, 1))))))))))))))))))));
select case case case case case case case case case case case case case case case case case case case case 1 when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end;
select case case case case case case case case case case case case case case case case case case case case a when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end when 1 then 1 when 2 then 2 else 3 end from t order by a;
select ((((((((((((((((((((((((((((((((((((((((1) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int;
select ((((((((((((((((((((((((((((((((((((((((a) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int from t order by a;
select ((((((((((((((((((((((((((((((((((((((((1, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int, 1) in ((1, 1), (2, 2)))::int;
select case (select case (select case (select case (select case (select case (select case (select case (select case (select case (select case (select case (select case (select case (select case (select case (select case (select case (select case (select case (select 1) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end) when 1 then 1 when 2 then 2 end;
select ((select ((select ((select ((select ((select ((select ((select ((select ((select ((select ((select ((select ((select ((select ((select ((select ((select ((select ((select ((select 1) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int) in (1, 2))::int;
select (select (select (select (select (select (select (select (select 1 as g group by g) as g group by g) as g group by g) as g group by g) as g group by g) as g group by g) as g group by g) as g group by g);
select (select (select (select (select (select (select (select (select 1 as g order by g) as g order by g) as g order by g) as g order by g) as g order by g) as g order by g) as g order by g) as g order by g);
select (with recursive q as (select (with recursive q as (select (with recursive q as (select (with recursive q as (select (with recursive q as (select (with recursive q as (select 1 as x union all select 5 from q where false) select x from q) as x union all select 5 from q where false) select x from q) as x union all select 5 from q where false) select x from q) as x union all select 5 from q where false) select x from q) as x union all select 5 from q where false) select x from q) as x union all select 5 from q where false) select x from q);
-- setup
drop schema nested_operands cascade;
