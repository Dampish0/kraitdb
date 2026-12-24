-- The built-in rows of pg_cast, pg_operator and pg_conversion.
select c.oid, castsource::regtype, casttarget::regtype, p.proname, castcontext, castmethod
  from pg_cast c left join pg_proc p on p.oid = c.castfunc
  where castsource in ('int4'::regtype, 'text'::regtype, 'timestamptz'::regtype, 'jsonb'::regtype)
    and c.oid < 16384 order by 2::text, 3::text;
select count(*), count(distinct castsource) from pg_cast where oid < 16384;
select count(*) from pg_cast c where c.oid < 16384 and castfunc <> 0
  and not exists (select 1 from pg_proc p where p.oid = c.castfunc);
select o.oid, oprname, oprkind, oprcanmerge, oprcanhash, oprleft::regtype, oprright::regtype, oprresult::regtype,
    oprcom, oprnegate, oprcode, oprrest, oprjoin
  from pg_operator o where oprleft = 'int4'::regtype and oprright = 'int4'::regtype and o.oid < 16384 order by oid;
select oid, oprname, oprleft::regtype, oprright::regtype, oprcode from pg_operator
  where oprname in ('||', '~~', '@>', '->>', '!!') and oid < 16384 order by oid;
select count(*) from pg_operator o where o.oid < 16384 and o.oprnamespace = 11
  and not exists (select 1 from pg_proc p where p.oid = o.oprcode);
select n.nspname, o.oprname, format_type(o.oprleft, null), format_type(o.oprright, null), format_type(o.oprresult, null)
  from pg_operator o left join pg_namespace n on n.oid = o.oprnamespace
  where o.oprname = '##' and pg_operator_is_visible(o.oid) order by 1, 2, 3, 4;
select 'int4pl'::regproc, 'eqsel'::regproc;
select pg_function_is_visible(177);
select oid, conname, conforencoding, contoencoding, condefault, pg_encoding_to_char(conforencoding),
    pg_encoding_to_char(contoencoding), pg_conversion_is_visible(oid)
  from pg_conversion where conname in ('iso_8859_1_to_utf8', 'utf8_to_iso_8859_1') order by 1;
-- pg_stat_io: PostgreSQL's rows.
select backend_type, object, context, reads is null, read_time is null, writes is null, write_time is null,
    writebacks is null, writeback_time is null, extends is null, extend_time is null, op_bytes, hits is null,
    evictions is null, reuses is null, fsyncs is null, fsync_time is null
  from pg_stat_io order by 1, 2, 3;
select pg_typeof(reads), pg_typeof(read_time), pg_typeof(stats_reset) from pg_stat_io limit 1;
