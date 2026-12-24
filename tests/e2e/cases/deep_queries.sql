-- Deep queries either run or report 54001. None may end the server.
create schema deep_queries;
set search_path = deep_queries;
create function run(q text) returns text language plpgsql as $$ declare r text; begin execute q into r; return r; exception when statement_too_complex then return sqlerrm; end $$;
select run('select ' || repeat('(select ',100) || '1' || repeat(')',100));
select run('select x from ' || repeat('(select x from ',90) || '(select 7 as x) z' || repeat(') y',90));
select run('select count(*) from (' || repeat('(',100) || 'select 1' || repeat(' union all select 1)',100) || ') s');
select run('select count(*) from (select 1' || repeat(' union all select 1',400) || ') s');
select run('select ' || repeat('(select ',4) || '1' || repeat(repeat('+1',900) || ')',4));
select run('select ' || repeat('(select ',15) || '1' || repeat(repeat('+1',950) || ')',15));
select run('select 1 where ' || repeat('exists (select 1 where ',15) || '1' || repeat(repeat('+1',950) || ' > 0)::int',15) || ' > 0');
-- Views nest their queries when they are read.
do $$ begin for i in 1..15 loop execute 'create view v' || i || ' as select ' || case when i=1 then '1' else '(select x from v' || i-1 || ')' end || repeat('+1',950) || ' as x'; end loop; end $$;
select x from v3;
select x from v15;
select run('select x from v15');
select 'still here';
set client_min_messages = warning;
drop schema deep_queries cascade;
