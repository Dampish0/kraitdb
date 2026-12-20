-- Derived from the PostgreSQL regression tests (PostgreSQL License)

-- feature base tables
CREATE TABLE rg_django (id int PRIMARY KEY,label varchar(64) NOT NULL, flag boolean DEFAULT false);

-- feature relation catalogs
SELECT c.relname, CASE WHEN c.relispartition THEN 'p' WHEN c.relkind IN ('m','v') THEN 'v' ELSE 't' END, obj_description(c.oid,'pg_class')
FROM pg_catalog.pg_class c LEFT JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
WHERE c.relkind IN ('f','m','p','r','v') AND n.nspname NOT IN ('pg_catalog','pg_toast')
  AND pg_catalog.pg_table_is_visible(c.oid) AND c.relname='rg_django' ORDER BY c.relname;
SELECT a.attname,a.attnotnull,a.atthasdef,pg_get_expr(ad.adbin,ad.adrelid),a.attidentity,col_description(a.attrelid,a.attnum)
FROM pg_attribute a LEFT JOIN pg_attrdef ad ON a.attrelid=ad.adrelid AND a.attnum=ad.adnum
WHERE a.attrelid='rg_django'::regclass AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum;
SELECT conname,contype,condeferrable,condeferred,pg_get_constraintdef(oid)
FROM pg_constraint WHERE conrelid='rg_django'::regclass ORDER BY conname;
SELECT * FROM "rg_django" LIMIT 1;
SELECT c.relname,n.nspname FROM pg_class c JOIN pg_namespace n ON c.relnamespace=n.oid WHERE c.relname='rg_django' ORDER BY 2,1;
SELECT i.relname,ix.indisunique,ix.indisprimary,pg_get_indexdef(ix.indexrelid) FROM pg_class i JOIN pg_index ix ON i.oid=ix.indexrelid WHERE ix.indrelid='rg_django'::regclass ORDER BY i.relname;
SELECT conname,pg_get_constraintdef(oid,true) FROM pg_constraint WHERE conrelid='rg_django'::regclass ORDER BY 1;
SELECT attname,format_type(atttypid,atttypmod) FROM pg_attribute WHERE attrelid='rg_django'::regclass AND attnum>0 ORDER BY attnum;
SELECT obj_description('rg_django'::regclass,'pg_class');
SELECT col_description('rg_django'::regclass,2);
SELECT has_table_privilege('rg_django','SELECT');
SELECT has_table_privilege(current_user,'rg_django','INSERT');
SELECT pg_get_indexdef('rg_django_pkey'::regclass);
SELECT to_regclass('public.rg_django')::text;

-- feature catalog functions
SELECT format_type(23,NULL);
SELECT format_type(1043,68);
SELECT has_schema_privilege('public','USAGE');
SELECT pg_is_in_recovery();

-- feature base tables
DROP TABLE rg_django;
