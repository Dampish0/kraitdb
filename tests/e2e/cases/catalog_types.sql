-- bool
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='bool';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='bool';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_bool';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_bool';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='bool';
SELECT to_regtype('pg_catalog.bool')::oid,to_regtype('pg_catalog.bool')::text;
SELECT to_regtype('_bool')::oid,to_regtype('_bool')::text;
SELECT format_type('bool'::regtype,-1);
-- bytea
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='bytea';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='bytea';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_bytea';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_bytea';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='bytea';
SELECT to_regtype('pg_catalog.bytea')::oid,to_regtype('pg_catalog.bytea')::text;
SELECT to_regtype('_bytea')::oid,to_regtype('_bytea')::text;
SELECT format_type('bytea'::regtype,-1);
-- char
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='char';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='char';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_char';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_char';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='char';
SELECT to_regtype('pg_catalog.char')::oid,to_regtype('pg_catalog.char')::text;
SELECT to_regtype('_char')::oid,to_regtype('_char')::text;
SELECT format_type('char'::regtype,-1);
-- name
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='name';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='name';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_name';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_name';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='name';
SELECT to_regtype('pg_catalog.name')::oid,to_regtype('pg_catalog.name')::text;
SELECT to_regtype('_name')::oid,to_regtype('_name')::text;
SELECT format_type('name'::regtype,-1);
-- int8
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='int8';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='int8';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_int8';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_int8';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='int8';
SELECT to_regtype('pg_catalog.int8')::oid,to_regtype('pg_catalog.int8')::text;
SELECT to_regtype('_int8')::oid,to_regtype('_int8')::text;
SELECT format_type('int8'::regtype,-1);
-- int2
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='int2';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='int2';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_int2';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_int2';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='int2';
SELECT to_regtype('pg_catalog.int2')::oid,to_regtype('pg_catalog.int2')::text;
SELECT to_regtype('_int2')::oid,to_regtype('_int2')::text;
SELECT format_type('int2'::regtype,-1);
-- int4
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='int4';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='int4';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_int4';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_int4';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='int4';
SELECT to_regtype('pg_catalog.int4')::oid,to_regtype('pg_catalog.int4')::text;
SELECT to_regtype('_int4')::oid,to_regtype('_int4')::text;
SELECT format_type('int4'::regtype,-1);
-- text
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='text';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='text';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_text';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_text';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='text';
SELECT to_regtype('pg_catalog.text')::oid,to_regtype('pg_catalog.text')::text;
SELECT to_regtype('_text')::oid,to_regtype('_text')::text;
SELECT format_type('text'::regtype,-1);
-- oid
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='oid';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='oid';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_oid';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_oid';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='oid';
SELECT to_regtype('pg_catalog.oid')::oid,to_regtype('pg_catalog.oid')::text;
SELECT to_regtype('_oid')::oid,to_regtype('_oid')::text;
SELECT format_type('oid'::regtype,-1);
-- float4
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='float4';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='float4';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_float4';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_float4';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='float4';
SELECT to_regtype('pg_catalog.float4')::oid,to_regtype('pg_catalog.float4')::text;
SELECT to_regtype('_float4')::oid,to_regtype('_float4')::text;
SELECT format_type('float4'::regtype,-1);
-- float8
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='float8';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='float8';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_float8';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_float8';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='float8';
SELECT to_regtype('pg_catalog.float8')::oid,to_regtype('pg_catalog.float8')::text;
SELECT to_regtype('_float8')::oid,to_regtype('_float8')::text;
SELECT format_type('float8'::regtype,-1);
-- numeric
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='numeric';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='numeric';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_numeric';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_numeric';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='numeric';
SELECT to_regtype('pg_catalog.numeric')::oid,to_regtype('pg_catalog.numeric')::text;
SELECT to_regtype('_numeric')::oid,to_regtype('_numeric')::text;
SELECT format_type('numeric'::regtype,-1);
-- bpchar
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='bpchar';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='bpchar';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_bpchar';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_bpchar';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='bpchar';
SELECT to_regtype('pg_catalog.bpchar')::oid,to_regtype('pg_catalog.bpchar')::text;
SELECT to_regtype('_bpchar')::oid,to_regtype('_bpchar')::text;
SELECT format_type('bpchar'::regtype,-1);
-- varchar
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='varchar';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='varchar';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_varchar';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_varchar';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='varchar';
SELECT to_regtype('pg_catalog.varchar')::oid,to_regtype('pg_catalog.varchar')::text;
SELECT to_regtype('_varchar')::oid,to_regtype('_varchar')::text;
SELECT format_type('varchar'::regtype,-1);
-- date
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='date';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='date';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_date';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_date';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='date';
SELECT to_regtype('pg_catalog.date')::oid,to_regtype('pg_catalog.date')::text;
SELECT to_regtype('_date')::oid,to_regtype('_date')::text;
SELECT format_type('date'::regtype,-1);
-- time
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='time';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='time';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_time';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_time';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='time';
SELECT to_regtype('pg_catalog.time')::oid,to_regtype('pg_catalog.time')::text;
SELECT to_regtype('_time')::oid,to_regtype('_time')::text;
SELECT format_type('time'::regtype,-1);
-- timetz
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='timetz';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='timetz';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_timetz';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_timetz';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='timetz';
SELECT to_regtype('pg_catalog.timetz')::oid,to_regtype('pg_catalog.timetz')::text;
SELECT to_regtype('_timetz')::oid,to_regtype('_timetz')::text;
SELECT format_type('timetz'::regtype,-1);
-- timestamp
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='timestamp';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='timestamp';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_timestamp';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_timestamp';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='timestamp';
SELECT to_regtype('pg_catalog.timestamp')::oid,to_regtype('pg_catalog.timestamp')::text;
SELECT to_regtype('_timestamp')::oid,to_regtype('_timestamp')::text;
SELECT format_type('timestamp'::regtype,-1);
-- timestamptz
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='timestamptz';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='timestamptz';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_timestamptz';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_timestamptz';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='timestamptz';
SELECT to_regtype('pg_catalog.timestamptz')::oid,to_regtype('pg_catalog.timestamptz')::text;
SELECT to_regtype('_timestamptz')::oid,to_regtype('_timestamptz')::text;
SELECT format_type('timestamptz'::regtype,-1);
-- interval
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='interval';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='interval';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_interval';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_interval';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='interval';
SELECT to_regtype('pg_catalog.interval')::oid,to_regtype('pg_catalog.interval')::text;
SELECT to_regtype('_interval')::oid,to_regtype('_interval')::text;
SELECT format_type('interval'::regtype,-1);
-- json
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='json';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='json';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_json';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_json';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='json';
SELECT to_regtype('pg_catalog.json')::oid,to_regtype('pg_catalog.json')::text;
SELECT to_regtype('_json')::oid,to_regtype('_json')::text;
SELECT format_type('json'::regtype,-1);
-- jsonb
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='jsonb';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='jsonb';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_jsonb';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_jsonb';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='jsonb';
SELECT to_regtype('pg_catalog.jsonb')::oid,to_regtype('pg_catalog.jsonb')::text;
SELECT to_regtype('_jsonb')::oid,to_regtype('_jsonb')::text;
SELECT format_type('jsonb'::regtype,-1);
-- jsonpath
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='jsonpath';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='jsonpath';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_jsonpath';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_jsonpath';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='jsonpath';
SELECT to_regtype('pg_catalog.jsonpath')::oid,to_regtype('pg_catalog.jsonpath')::text;
SELECT to_regtype('_jsonpath')::oid,to_regtype('_jsonpath')::text;
SELECT format_type('jsonpath'::regtype,-1);
-- uuid
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='uuid';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='uuid';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_uuid';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_uuid';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='uuid';
SELECT to_regtype('pg_catalog.uuid')::oid,to_regtype('pg_catalog.uuid')::text;
SELECT to_regtype('_uuid')::oid,to_regtype('_uuid')::text;
SELECT format_type('uuid'::regtype,-1);
-- inet
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='inet';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='inet';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_inet';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_inet';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='inet';
SELECT to_regtype('pg_catalog.inet')::oid,to_regtype('pg_catalog.inet')::text;
SELECT to_regtype('_inet')::oid,to_regtype('_inet')::text;
SELECT format_type('inet'::regtype,-1);
-- cidr
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='cidr';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='cidr';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_cidr';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_cidr';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='cidr';
SELECT to_regtype('pg_catalog.cidr')::oid,to_regtype('pg_catalog.cidr')::text;
SELECT to_regtype('_cidr')::oid,to_regtype('_cidr')::text;
SELECT format_type('cidr'::regtype,-1);
-- regclass
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='regclass';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='regclass';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_regclass';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_regclass';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='regclass';
SELECT to_regtype('pg_catalog.regclass')::oid,to_regtype('pg_catalog.regclass')::text;
SELECT to_regtype('_regclass')::oid,to_regtype('_regclass')::text;
SELECT format_type('regclass'::regtype,-1);
-- regtype
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='regtype';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='regtype';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_regtype';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_regtype';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='regtype';
SELECT to_regtype('pg_catalog.regtype')::oid,to_regtype('pg_catalog.regtype')::text;
SELECT to_regtype('_regtype')::oid,to_regtype('_regtype')::text;
SELECT format_type('regtype'::regtype,-1);
-- regnamespace
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='regnamespace';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='regnamespace';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_regnamespace';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_regnamespace';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='regnamespace';
SELECT to_regtype('pg_catalog.regnamespace')::oid,to_regtype('pg_catalog.regnamespace')::text;
SELECT to_regtype('_regnamespace')::oid,to_regtype('_regnamespace')::text;
SELECT format_type('regnamespace'::regtype,-1);
-- regproc
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='regproc';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='regproc';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_regproc';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_regproc';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='regproc';
SELECT to_regtype('pg_catalog.regproc')::oid,to_regtype('pg_catalog.regproc')::text;
SELECT to_regtype('_regproc')::oid,to_regtype('_regproc')::text;
SELECT format_type('regproc'::regtype,-1);
-- int4range
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='int4range';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='int4range';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_int4range';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_int4range';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='int4range';
SELECT to_regtype('pg_catalog.int4range')::oid,to_regtype('pg_catalog.int4range')::text;
SELECT to_regtype('_int4range')::oid,to_regtype('_int4range')::text;
SELECT format_type('int4range'::regtype,-1);
-- int8range
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='int8range';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='int8range';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_int8range';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_int8range';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='int8range';
SELECT to_regtype('pg_catalog.int8range')::oid,to_regtype('pg_catalog.int8range')::text;
SELECT to_regtype('_int8range')::oid,to_regtype('_int8range')::text;
SELECT format_type('int8range'::regtype,-1);
-- daterange
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='daterange';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='daterange';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_daterange';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_daterange';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='daterange';
SELECT to_regtype('pg_catalog.daterange')::oid,to_regtype('pg_catalog.daterange')::text;
SELECT to_regtype('_daterange')::oid,to_regtype('_daterange')::text;
SELECT format_type('daterange'::regtype,-1);
-- numrange
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='numrange';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='numrange';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_numrange';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_numrange';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='numrange';
SELECT to_regtype('pg_catalog.numrange')::oid,to_regtype('pg_catalog.numrange')::text;
SELECT to_regtype('_numrange')::oid,to_regtype('_numrange')::text;
SELECT format_type('numrange'::regtype,-1);
-- tsrange
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='tsrange';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='tsrange';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_tsrange';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_tsrange';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='tsrange';
SELECT to_regtype('pg_catalog.tsrange')::oid,to_regtype('pg_catalog.tsrange')::text;
SELECT to_regtype('_tsrange')::oid,to_regtype('_tsrange')::text;
SELECT format_type('tsrange'::regtype,-1);
-- tstzrange
SELECT t.oid,t.typname,t.typlen,t.typbyval,t.typtype,t.typcategory,t.typalign,t.typstorage FROM pg_type t WHERE t.typname='tstzrange';
SELECT t.typname,format_type(t.oid,NULL),t.typarray::regtype::text,pg_type_is_visible(t.oid) FROM pg_type t WHERE t.typname='tstzrange';
SELECT a.oid,a.typname,a.typlen,a.typbyval,a.typtype,a.typcategory,a.typelem::regtype::text FROM pg_type a WHERE a.typname='_tstzrange';
SELECT a.typname,e.typname FROM pg_type a JOIN pg_type e ON a.typelem=e.oid WHERE a.typname='_tstzrange';
SELECT t.typname,n.nspname,t.typdelim,t.typisdefined FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE t.typname='tstzrange';
SELECT to_regtype('pg_catalog.tstzrange')::oid,to_regtype('pg_catalog.tstzrange')::text;
SELECT to_regtype('_tstzrange')::oid,to_regtype('_tstzrange')::text;
SELECT format_type('tstzrange'::regtype,-1);
SELECT format_type(1042,5),format_type(1043,5),format_type(1700,65542);
SELECT format_type(1042,6),format_type(1043,6),format_type(1700,131078);
SELECT format_type(1042,12),format_type(1043,12),format_type(1700,524294);
SELECT format_type(1042,20),format_type(1043,20),format_type(1700,1048582);
SELECT format_type(1042,28),format_type(1043,28),format_type(1700,1572870);
SELECT format_type(1042,36),format_type(1043,36),format_type(1700,2097158);
SELECT format_type(1042,67),format_type(1043,67),format_type(1700,4128774);
SELECT format_type(1042,104),format_type(1043,104),format_type(1700,6553606);
SELECT format_type(1042,259),format_type(1043,259),format_type(1700,16711686);
SELECT format_type(1042,1028),format_type(1043,1028),format_type(1700,67108870);
