-- setup
drop table if exists w28_dt;
drop domain if exists w28_dp;
-- a parameter that goes into a domain is of the domain
create domain w28_dp as int check (value > 0);
create table w28_dt (a w28_dp, b w28_dp[]);
prepare w28_ins as insert into w28_dt values ($1, $2);
prepare w28_cast as select $1::w28_dp;
prepare w28_upd as update w28_dt set a = $1 where a = $2;
select name::text, parameter_types::text from pg_prepared_statements where name like 'w28\_%' order by 1;
execute w28_ins(1, '{2}');
execute w28_ins(-1, null);
execute w28_cast(-5);
execute w28_cast(5);
execute w28_upd(3, 1);
select a::int, b::int[] from w28_dt;
-- cleanup
deallocate all;
drop table w28_dt;
drop domain w28_dp;
