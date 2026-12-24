-- A parenthesised query after IN, ANY, ALL, EXISTS or as a value may itself
-- begin with a parenthesis.
-- setup
drop schema if exists w19orm_par cascade;
create schema w19orm_par;
set search_path = w19orm_par;
create table a(id int);
create table b(id int);
insert into a values (1), (2), (3);
insert into b values (2), (3), (4);
select id from a where id in ((select id from a) union (select id from b) order by 1 limit 1);
select id from a where id in ((select id from a where id = 1) union (select id from b where id = 3)) order by id;
select id from a where id not in ((select id from a) intersect (select id from b)) order by id;
select id from a where id = any ((select id from b) except (select 2)) order by id;
select id from a where id < all ((select id from b) order by 1 desc limit 1) order by id;
select id from a where exists ((select 1 from b where b.id = a.id) union (select 1 where false)) order by id;
select id, ((select id from b order by 1 desc) limit 1) from a order by 1;
select ((select 1) union (select 1));
select ((select id from a) order by 1 offset 2);
select id from a where id in ((select id from b)) order by id;
select id from a where id in (((select id from b))) order by id;
select id from a where id in ((select id from b limit 1)) order by id;
select id from a where id in ((1), (2)) order by id;
select id from a where id in ((select 1), 2) order by id;
select id from a where id in ((select 1) + 1, 3) order by id;
select id from a where id in (((1)), 3) order by id;
select id from a where id = any (((select array[1,2])));
select id from a where id = any ((array[1,2])) order by id;
select (((1))), ((select 2));
select id from a where id in ((((((((((select id from b) union select 1)))))))))  order by id;
select ((select id from a));
drop schema w19orm_par cascade;
