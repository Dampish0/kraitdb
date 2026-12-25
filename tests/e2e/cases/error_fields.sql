-- The fields `s`, `t`, `c`, `d` and `n` of errors, read through PL/pgSQL.
drop schema if exists errf cascade;
create schema errf;
set search_path = errf;
-- multi
create function fields(q text) returns text language plpgsql as $$
declare st text; s text; t text; c text; d text; n text; m text;
begin
  execute q;
  return 'no error';
exception when others then
  get stacked diagnostics st = returned_sqlstate, m = message_text, s = schema_name, t = table_name,
    c = column_name, d = pg_datatype_name, n = constraint_name;
  return format('%s s=%s t=%s c=%s d=%s n=%s: %s', st, s, t, c, d, n, m);
end $$;
-- end
create domain posint as int check (value > 0);
create domain nn as text not null;
create domain outer_int as posint check (value < 100);
create table p(id int primary key, a int not null, b posint, c int check (c > 0), d nn);
create table ch(id int, pid int references p, constraint ex exclude using btree (id with =));
insert into p values (1,1,1,1,'x');
select fields($$insert into p values (1,1,1,1,'x')$$);
select fields($$insert into p values (2,null,1,1,'x')$$);
select fields($$insert into p values (2,1,-1,1,'x')$$);
select fields($$insert into p values (2,1,1,-1,'x')$$);
select fields($$insert into p values (2,1,1,1,null)$$);
select fields($$select (-1)::posint$$);
select fields($$select null::nn$$);
select fields($$select 200::outer_int$$);
select fields($$select (-1)::outer_int$$);
select fields($$insert into ch values (1,7)$$);
insert into ch values (1,1);
select fields($$insert into ch values (1,1)$$);
select fields($$delete from p$$);
select fields($$update p set id = 5$$);
create view v as select * from p where a > 0 with check option;
select fields($$insert into v values (3,-1,1,1,'y')$$);
create table pt(a int) partition by range(a);
create table pt1 partition of pt for values from (0) to (10);
select fields($$insert into pt values (100)$$);
select fields($$insert into pt1 values (100)$$);
create table q(x int, y int);
insert into q values (-1,null),(-1,null);
select fields($$alter table q add constraint xpos check (x > 0)$$);
select fields($$alter table q alter y set not null$$);
select fields($$alter table q add primary key (y)$$);
select fields($$alter table q add z int not null$$);
select fields($$create unique index qx on q(x)$$);
select fields($$alter table q add unique (x)$$);
select fields($$alter table q add constraint qfk foreign key (x) references p$$);
alter table q add constraint nv check (x > 0) not valid;
select fields($$alter table q validate constraint nv$$);
create domain d2 as int;
create table u(v d2);
insert into u values (-1),(null);
select fields($$alter domain d2 add constraint d2pos check (value > 0)$$);
select fields($$alter domain d2 set not null$$);
select fields($$create table ex2(r int4range, exclude using gist (r with &&)); insert into ex2 values ('[1,5)'),('[2,3)')$$);
create table ex3(r int4range);
insert into ex3 values ('[1,5)'),('[2,3)');
select fields($$alter table ex3 add constraint ex3e exclude using gist (r with &&)$$);
create table d3(a int unique deferrable);
select fields($$insert into d3 values (1),(1)$$);
select fields($$drop table p$$);
select fields($$raise_nothing$$);
-- multi
do $$ declare c text; d text; t text; s text; n text;
begin
  raise exception 'm' using column = 'col', datatype = 'dt', table = 'tab', schema = 'sch', constraint = 'con';
exception when others then
  get stacked diagnostics c = column_name, d = pg_datatype_name, t = table_name, s = schema_name, n = constraint_name;
  raise notice 's=% t=% c=% d=% n=%', s, t, c, d, n;
end $$;
-- end
drop schema errf cascade;
