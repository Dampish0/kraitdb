\set ON_ERROR_STOP on
SELECT $1::int + 1 AS answer, $2::text AS literal
\bind 41 'O''Brien'
\g
CREATE TABLE proto_psql (i int, s text);
\copy proto_psql from stdin with (format csv, header)
i,s
1,"a,b"
2,"a""b"
3,
\.
\copy (select * from proto_psql order by i) to stdout with (format csv, header, force_quote *)
DROP TABLE proto_psql;
