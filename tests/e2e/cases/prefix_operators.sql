-- A prefix operator other than a sign takes all the arithmetic after it.
select ~1 + 2 as a, ~1 * 2 as b, ~1 % 2 as c, (~1) + 2 as d, ~(1) + 2 as e;
select @ -5 + 2 as a, @ -5 - 3 as b, @ 3 - 5 as c, (@ -5) - 3 as d, @ -5 * 2 as e;
select |/ 16 + 9 as a, |/ 4 * 4 as b, ||/ 27 - 19 as c, |/ 16.0::float8 + ||/ 27.0::float8 as d;
-- It takes them to the right of a tighter operator, too.
select 5 + ~ 1 + 2 as a, 5 * @ -3 * 2 as b, 2 ^ @ -3 + 1 as c, 1 - ~ 1 * 2 as d, 2 ^ ~ 1 * 2 as e, 1 - ~ 1 | 2 as f;
select - @ 3 - 5 as a, @ - 3 - 5 as b, ~ ~ 1 + 1 as c, @ @ -3 - 5 as d;
-- Other operators and comparisons end it.
select ~1 | 2 as a, @ 3 - 5 | 8 as b, 1 | ~ 2 | 4 as c, 1 | ~ 1 + 1 | 2 as d, ~ 5 & 4 as e, ~ 5 # 4 + 1 as f, ~ 1 || 'x' as g;
select ~1 = -2 as a, not ~1 = 2 as b, ~ 1 between -3 and 0 as c, ~1 in (-2) as d, ~ 1 is null as e, 1 < ~ 1 + 1 as f, @ -3 between 2 + 1 and 4 as g;
-- Signs and casts stay tighter.
select - 2 ^ 2 as a, 2 ^ - 1 as b, 2 * - 3 + 1 as c, - 3 - 1 as d, @ -1.5::numeric - 2 as e, @ -1.5::numeric::int - 2 as f, ~ -1::int8 as g, (~1)::text as h;
select @ (array[-1,2])[1] - 2 as a, ~ '10.0.0.1'::inet - 1 as b, ~ b'101' || b'1' as c;
select operator(pg_catalog.~) 1 + 2 as a, operator(pg_catalog.-) 1 + 2 as b, operator(pg_catalog.@) -5 - 3 as c, operator(pg_catalog.-) 1 | 2 as d;
select @-@ '((0,0),(1,1))'::lseg + 1;
select # '((0,0),(1,1))'::path + 1;
select !! 'a'::tsquery && 'b'::tsquery as a, !! 'a'::tsquery || 'b'::tsquery as b;
create table prefix_t(a int, b int, f float8);
insert into prefix_t values (5, 2, 16), (-7, 1, 9);
create view prefix_v as select ~a + b as x, (~a) + b as y, @ a - 3 as z, (@ a) - 3 as w, - @ a as m, ~ (a | b) as n, ~a | b as o, |/ f * 2 as p, @ - a as q, b - ~ a as r, b * (@ a) as s from prefix_t;
select pg_get_viewdef('prefix_v'), pg_get_viewdef('prefix_v', true);
select * from prefix_v;
select a, b from prefix_t where @ a - b > 4 order by ~a + b;
do $$ declare n int := -5; begin raise notice '% %', @ n - 3, ~n + 1; end $$;
drop view prefix_v;
drop table prefix_t;
