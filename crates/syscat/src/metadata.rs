//! PostgreSQL 17.11 catalog layouts and built-in identifiers, read from the C locale reference.
// OID | namespace | name | kind | column:wire_oid ...
pub const LAYOUT: &str = "826|11|pg_default_acl|r|oid:26 defaclrole:26 defaclnamespace:26 defaclobjtype:18 defaclacl:1034
1213|11|pg_tablespace|r|oid:26 spcname:19 spcowner:26 spcacl:1034 spcoptions:1009
1214|11|pg_shdepend|r|dbid:26 classid:26 objid:26 objsubid:23 refclassid:26 refobjid:26 deptype:18
1247|11|pg_type|r|oid:26 typname:19 typnamespace:26 typowner:26 typlen:21 typbyval:16 typtype:18 typcategory:18 typispreferred:16 typisdefined:16 typdelim:18 typrelid:26 typsubscript:24 typelem:26 typarray:26 typinput:24 typoutput:24 typreceive:24 typsend:24 typmodin:24 typmodout:24 typanalyze:24 typalign:18 typstorage:18 typnotnull:16 typbasetype:26 typtypmod:23 typndims:23 typcollation:26 typdefaultbin:194 typdefault:25 typacl:1034
1249|11|pg_attribute|r|attrelid:26 attname:19 atttypid:26 attlen:21 attnum:21 attcacheoff:23 atttypmod:23 attndims:21 attbyval:16 attalign:18 attstorage:18 attcompression:18 attnotnull:16 atthasdef:16 atthasmissing:16 attidentity:18 attgenerated:18 attisdropped:16 attislocal:16 attinhcount:21 attcollation:26 attstattarget:21 attacl:1034 attoptions:1009 attfdwoptions:1009 attmissingval:2277
1255|11|pg_proc|r|oid:26 proname:19 pronamespace:26 proowner:26 prolang:26 procost:700 prorows:700 provariadic:26 prosupport:24 prokind:18 prosecdef:16 proleakproof:16 proisstrict:16 proretset:16 provolatile:18 proparallel:18 pronargs:21 pronargdefaults:21 prorettype:26 proargtypes:30 proallargtypes:1028 proargmodes:1002 proargnames:1009 proargdefaults:194 protrftypes:1028 prosrc:25 probin:25 prosqlbody:194 proconfig:1009 proacl:1034
1259|11|pg_class|r|oid:26 relname:19 relnamespace:26 reltype:26 reloftype:26 relowner:26 relam:26 relfilenode:26 reltablespace:26 relpages:23 reltuples:700 relallvisible:23 reltoastrelid:26 relhasindex:16 relisshared:16 relpersistence:18 relkind:18 relnatts:21 relchecks:21 relhasrules:16 relhastriggers:16 relhassubclass:16 relrowsecurity:16 relforcerowsecurity:16 relispopulated:16 relreplident:18 relispartition:16 relrewrite:26 relfrozenxid:28 relminmxid:28 relacl:1034 reloptions:1009 relpartbound:194
1260|11|pg_authid|r|oid:26 rolname:19 rolsuper:16 rolinherit:16 rolcreaterole:16 rolcreatedb:16 rolcanlogin:16 rolreplication:16 rolbypassrls:16 rolconnlimit:23 rolpassword:25 rolvaliduntil:1184
1261|11|pg_auth_members|r|oid:26 roleid:26 member:26 grantor:26 admin_option:16 inherit_option:16 set_option:16
1262|11|pg_database|r|oid:26 datname:19 datdba:26 encoding:23 datlocprovider:18 datistemplate:16 datallowconn:16 dathasloginevt:16 datconnlimit:23 datfrozenxid:28 datminmxid:28 dattablespace:26 datcollate:25 datctype:25 datlocale:25 daticurules:25 datcollversion:25 datacl:1034
1417|11|pg_foreign_server|r|oid:26 srvname:19 srvowner:26 srvfdw:26 srvtype:25 srvversion:25 srvacl:1034 srvoptions:1009
1418|11|pg_user_mapping|r|oid:26 umuser:26 umserver:26 umoptions:1009
2224|11|pg_sequence|r|seqrelid:26 seqtypid:26 seqstart:20 seqincrement:20 seqmax:20 seqmin:20 seqcache:20 seqcycle:16
2328|11|pg_foreign_data_wrapper|r|oid:26 fdwname:19 fdwowner:26 fdwhandler:26 fdwvalidator:26 fdwacl:1034 fdwoptions:1009
3592|11|pg_shseclabel|r|objoid:26 classoid:26 provider:25 label:25
6243|11|pg_parameter_acl|r|oid:26 parname:25 paracl:1034
2396|11|pg_shdescription|r|objoid:26 classoid:26 description:25
2600|11|pg_aggregate|r|aggfnoid:24 aggkind:18 aggnumdirectargs:21 aggtransfn:24 aggfinalfn:24 aggcombinefn:24 aggserialfn:24 aggdeserialfn:24 aggmtransfn:24 aggminvtransfn:24 aggmfinalfn:24 aggfinalextra:16 aggmfinalextra:16 aggfinalmodify:18 aggmfinalmodify:18 aggsortop:26 aggtranstype:26 aggtransspace:23 aggmtranstype:26 aggmtransspace:23 agginitval:25 aggminitval:25
2601|11|pg_am|r|oid:26 amname:19 amhandler:24 amtype:18
2602|11|pg_amop|r|oid:26 amopfamily:26 amoplefttype:26 amoprighttype:26 amopstrategy:21 amoppurpose:18 amopopr:26 amopmethod:26 amopsortfamily:26
2603|11|pg_amproc|r|oid:26 amprocfamily:26 amproclefttype:26 amprocrighttype:26 amprocnum:21 amproc:24
2604|11|pg_attrdef|r|oid:26 adrelid:26 adnum:21 adbin:194
2605|11|pg_cast|r|oid:26 castsource:26 casttarget:26 castfunc:26 castcontext:18 castmethod:18
2606|11|pg_constraint|r|oid:26 conname:19 connamespace:26 contype:18 condeferrable:16 condeferred:16 convalidated:16 conrelid:26 contypid:26 conindid:26 conparentid:26 confrelid:26 confupdtype:18 confdeltype:18 confmatchtype:18 conislocal:16 coninhcount:21 connoinherit:16 conkey:1005 confkey:1005 conpfeqop:1028 conppeqop:1028 conffeqop:1028 confdelsetcols:1005 conexclop:1028 conbin:194
2607|11|pg_conversion|r|oid:26 conname:19 connamespace:26 conowner:26 conforencoding:23 contoencoding:23 conproc:24 condefault:16
2608|11|pg_depend|r|classid:26 objid:26 objsubid:23 refclassid:26 refobjid:26 refobjsubid:23 deptype:18
2609|11|pg_description|r|objoid:26 classoid:26 objsubid:23 description:25
2610|11|pg_index|r|indexrelid:26 indrelid:26 indnatts:21 indnkeyatts:21 indisunique:16 indnullsnotdistinct:16 indisprimary:16 indisexclusion:16 indimmediate:16 indisclustered:16 indisvalid:16 indcheckxmin:16 indisready:16 indislive:16 indisreplident:16 indkey:22 indcollation:30 indclass:30 indoption:22 indexprs:194 indpred:194
2611|11|pg_inherits|r|inhrelid:26 inhparent:26 inhseqno:23 inhdetachpending:16
2612|11|pg_language|r|oid:26 lanname:19 lanowner:26 lanispl:16 lanpltrusted:16 lanplcallfoid:26 laninline:26 lanvalidator:26 lanacl:1034
2615|11|pg_namespace|r|oid:26 nspname:19 nspowner:26 nspacl:1034
2616|11|pg_opclass|r|oid:26 opcmethod:26 opcname:19 opcnamespace:26 opcowner:26 opcfamily:26 opcintype:26 opcdefault:16 opckeytype:26
2617|11|pg_operator|r|oid:26 oprname:19 oprnamespace:26 oprowner:26 oprkind:18 oprcanmerge:16 oprcanhash:16 oprleft:26 oprright:26 oprresult:26 oprcom:26 oprnegate:26 oprcode:24 oprrest:24 oprjoin:24
2618|11|pg_rewrite|r|oid:26 rulename:19 ev_class:26 ev_type:18 ev_enabled:18 is_instead:16 ev_qual:194 ev_action:194
2620|11|pg_trigger|r|oid:26 tgrelid:26 tgparentid:26 tgname:19 tgfoid:26 tgtype:21 tgenabled:18 tgisinternal:16 tgconstrrelid:26 tgconstrindid:26 tgconstraint:26 tgdeferrable:16 tginitdeferred:16 tgnargs:21 tgattr:22 tgargs:17 tgqual:194 tgoldtable:19 tgnewtable:19
2753|11|pg_opfamily|r|oid:26 opfmethod:26 opfname:19 opfnamespace:26 opfowner:26
2613|11|pg_largeobject|r|loid:26 pageno:23 data:17
2995|11|pg_largeobject_metadata|r|oid:26 lomowner:26 lomacl:1034
3079|11|pg_extension|r|oid:26 extname:19 extowner:26 extnamespace:26 extrelocatable:16 extversion:25 extconfig:1028 extcondition:1009
3118|11|pg_foreign_table|r|ftrelid:26 ftserver:26 ftoptions:1009
3256|11|pg_policy|r|oid:26 polname:19 polrelid:26 polcmd:18 polpermissive:16 polroles:1028 polqual:194 polwithcheck:194
3350|11|pg_partitioned_table|r|partrelid:26 partstrat:18 partnatts:21 partdefid:26 partattrs:22 partclass:30 partcollation:30 partexprs:194
2619|11|pg_statistic|r|starelid:26 staattnum:21 stainherit:16 stanullfrac:700 stawidth:23 stadistinct:700 stakind1:21 stakind2:21 stakind3:21 stakind4:21 stakind5:21 staop1:26 staop2:26 staop3:26 staop4:26 staop5:26 stacoll1:26 stacoll2:26 stacoll3:26 stacoll4:26 stacoll5:26 stanumbers1:1021 stanumbers2:1021 stanumbers3:1021 stanumbers4:1021 stanumbers5:1021 stavalues1:2277 stavalues2:2277 stavalues3:2277 stavalues4:2277 stavalues5:2277
12053|11|pg_stats|v|schemaname:19 tablename:19 attname:19 inherited:16 null_frac:700 avg_width:23 n_distinct:700 most_common_vals:2277 most_common_freqs:1021 histogram_bounds:2277 correlation:700 most_common_elems:2277 most_common_elem_freqs:1021 elem_count_histogram:1021 range_length_histogram:2277 range_empty_frac:700 range_bounds_histogram:2277
12142|11|pg_stat_all_tables|v|relid:26 schemaname:19 relname:19 seq_scan:20 last_seq_scan:1184 seq_tup_read:20 idx_scan:20 last_idx_scan:1184 idx_tup_fetch:20 n_tup_ins:20 n_tup_upd:20 n_tup_del:20 n_tup_hot_upd:20 n_tup_newpage_upd:20 n_live_tup:20 n_dead_tup:20 n_mod_since_analyze:20 n_ins_since_vacuum:20 last_vacuum:1184 last_autovacuum:1184 last_analyze:1184 last_autoanalyze:1184 vacuum_count:20 autovacuum_count:20 analyze_count:20 autoanalyze_count:20
12152|11|pg_stat_sys_tables|v|relid:26 schemaname:19 relname:19 seq_scan:20 last_seq_scan:1184 seq_tup_read:20 idx_scan:20 last_idx_scan:1184 idx_tup_fetch:20 n_tup_ins:20 n_tup_upd:20 n_tup_del:20 n_tup_hot_upd:20 n_tup_newpage_upd:20 n_live_tup:20 n_dead_tup:20 n_mod_since_analyze:20 n_ins_since_vacuum:20 last_vacuum:1184 last_autovacuum:1184 last_analyze:1184 last_autoanalyze:1184 vacuum_count:20 autovacuum_count:20 analyze_count:20 autoanalyze_count:20
12161|11|pg_stat_user_tables|v|relid:26 schemaname:19 relname:19 seq_scan:20 last_seq_scan:1184 seq_tup_read:20 idx_scan:20 last_idx_scan:1184 idx_tup_fetch:20 n_tup_ins:20 n_tup_upd:20 n_tup_del:20 n_tup_hot_upd:20 n_tup_newpage_upd:20 n_live_tup:20 n_dead_tup:20 n_mod_since_analyze:20 n_ins_since_vacuum:20 last_vacuum:1184 last_autovacuum:1184 last_analyze:1184 last_autoanalyze:1184 vacuum_count:20 autovacuum_count:20 analyze_count:20 autoanalyze_count:20
12170|11|pg_statio_all_tables|v|relid:26 schemaname:19 relname:19 heap_blks_read:20 heap_blks_hit:20 idx_blks_read:20 idx_blks_hit:20 toast_blks_read:20 toast_blks_hit:20 tidx_blks_read:20 tidx_blks_hit:20
12175|11|pg_statio_sys_tables|v|relid:26 schemaname:19 relname:19 heap_blks_read:20 heap_blks_hit:20 idx_blks_read:20 idx_blks_hit:20 toast_blks_read:20 toast_blks_hit:20 tidx_blks_read:20 tidx_blks_hit:20
12179|11|pg_statio_user_tables|v|relid:26 schemaname:19 relname:19 heap_blks_read:20 heap_blks_hit:20 idx_blks_read:20 idx_blks_hit:20 toast_blks_read:20 toast_blks_hit:20 tidx_blks_read:20 tidx_blks_hit:20
12183|11|pg_stat_all_indexes|v|relid:26 indexrelid:26 schemaname:19 relname:19 indexrelname:19 idx_scan:20 last_idx_scan:1184 idx_tup_read:20 idx_tup_fetch:20
12188|11|pg_stat_sys_indexes|v|relid:26 indexrelid:26 schemaname:19 relname:19 indexrelname:19 idx_scan:20 last_idx_scan:1184 idx_tup_read:20 idx_tup_fetch:20
12192|11|pg_stat_user_indexes|v|relid:26 indexrelid:26 schemaname:19 relname:19 indexrelname:19 idx_scan:20 last_idx_scan:1184 idx_tup_read:20 idx_tup_fetch:20
12196|11|pg_statio_all_indexes|v|relid:26 indexrelid:26 schemaname:19 relname:19 indexrelname:19 idx_blks_read:20 idx_blks_hit:20
12201|11|pg_statio_sys_indexes|v|relid:26 indexrelid:26 schemaname:19 relname:19 indexrelname:19 idx_blks_read:20 idx_blks_hit:20
12205|11|pg_statio_user_indexes|v|relid:26 indexrelid:26 schemaname:19 relname:19 indexrelname:19 idx_blks_read:20 idx_blks_hit:20
12297|11|pg_stat_io|v|backend_type:25 object:25 context:25 reads:20 read_time:701 writes:20 write_time:701 writebacks:20 writeback_time:701 extends:20 extend_time:701 op_bytes:20 hits:20 evictions:20 reuses:20 fsyncs:20 fsync_time:701 stats_reset:1184
12390|2200|pg_stat_statements|v|userid:26 dbid:26 toplevel:16 queryid:20 query:25 plans:20 total_plan_time:701 min_plan_time:701 max_plan_time:701 mean_plan_time:701 stddev_plan_time:701 calls:20 total_exec_time:701 min_exec_time:701 max_exec_time:701 mean_exec_time:701 stddev_exec_time:701 rows:20 shared_blks_hit:20 shared_blks_read:20 shared_blks_dirtied:20 shared_blks_written:20 local_blks_hit:20 local_blks_read:20 local_blks_dirtied:20 local_blks_written:20 temp_blks_read:20 temp_blks_written:20 shared_blk_read_time:701 shared_blk_write_time:701 local_blk_read_time:701 local_blk_write_time:701 temp_blk_read_time:701 temp_blk_write_time:701 wal_records:20 wal_fpi:20 wal_bytes:1700 jit_functions:20 jit_generation_time:701 jit_inlining_count:20 jit_inlining_time:701 jit_optimization_count:20 jit_optimization_time:701 jit_emission_count:20 jit_emission_time:701 jit_deform_count:20 jit_deform_time:701 stats_since:1184 minmax_stats_since:1184
12391|2200|pg_stat_statements_info|v|dealloc:20 stats_reset:1184
12081|11|pg_available_extensions|v|name:19 default_version:25 installed_version:25 comment:25
12085|11|pg_available_extension_versions|v|name:19 version:25 installed:16 superuser:16 trusted:16 relocatable:16 schema:19 requires:1003 comment:25
3429|11|pg_statistic_ext_data|r|stxoid:26 stxdinherit:16 stxdndistinct:3361 stxddependencies:3402 stxdmcv:5017 stxdexpr:10028
12058|11|pg_stats_ext|v|schemaname:19 tablename:19 statistics_schemaname:19 statistics_name:19 statistics_owner:19 attnames:1003 exprs:1009 kinds:1002 inherited:16 n_distinct:3361 dependencies:3402 most_common_vals:1009 most_common_val_nulls:1000 most_common_freqs:1022 most_common_base_freqs:1022
3381|11|pg_statistic_ext|r|oid:26 stxrelid:26 stxname:19 stxnamespace:26 stxowner:26 stxkeys:22 stxstattarget:21 stxkind:1002 stxexprs:194
3394|11|pg_init_privs|r|objoid:26 classoid:26 objsubid:23 privtype:18 initprivs:1034
3456|11|pg_collation|r|oid:26 collname:19 collnamespace:26 collowner:26 collprovider:18 collisdeterministic:16 collencoding:23 collcollate:25 collctype:25 colllocale:25 collicurules:25 collversion:25
3466|11|pg_event_trigger|r|oid:26 evtname:19 evtevent:19 evtowner:26 evtfoid:26 evtenabled:18 evttags:1009
3501|11|pg_enum|r|oid:26 enumtypid:26 enumsortorder:700 enumlabel:19
3541|11|pg_range|r|rngtypid:26 rngsubtype:26 rngmultitypid:26 rngcollation:26 rngsubopc:26 rngcanonical:24 rngsubdiff:24
3576|11|pg_transform|r|oid:26 trftype:26 trflang:26 trffromsql:24 trftosql:24
3600|11|pg_ts_dict|r|oid:26 dictname:19 dictnamespace:26 dictowner:26 dicttemplate:26 dictinitoption:25
3601|11|pg_ts_parser|r|oid:26 prsname:19 prsnamespace:26 prsstart:24 prstoken:24 prsend:24 prsheadline:24 prslextype:24
3602|11|pg_ts_config|r|oid:26 cfgname:19 cfgnamespace:26 cfgowner:26 cfgparser:26
3603|11|pg_ts_config_map|r|mapcfg:26 maptokentype:23 mapseqno:23 mapdict:26
3764|11|pg_ts_template|r|oid:26 tmplname:19 tmplnamespace:26 tmplinit:24 tmpllexize:24
6100|11|pg_subscription|r|oid:26 subdbid:26 subskiplsn:3220 subname:19 subowner:26 subenabled:16 subbinary:16 substream:18 subtwophasestate:18 subdisableonerr:16 subpasswordrequired:16 subrunasowner:16 subfailover:16 subconninfo:25 subslotname:19 subsynccommit:25 subpublications:1009 suborigin:25
6104|11|pg_publication|r|oid:26 pubname:19 pubowner:26 puballtables:16 pubinsert:16 pubupdate:16 pubdelete:16 pubtruncate:16 pubviaroot:16
6106|11|pg_publication_rel|r|oid:26 prpubid:26 prrelid:26 prqual:194 prattrs:22
6237|11|pg_publication_namespace|r|oid:26 pnpubid:26 pnnspid:26
12005|11|pg_shadow|v|usename:19 usesysid:26 usecreatedb:16 usesuper:16 userepl:16 usebypassrls:16 passwd:25 valuntil:1184 useconfig:1009
12014|11|pg_user|v|usename:19 usesysid:26 usecreatedb:16 usesuper:16 userepl:16 usebypassrls:16 passwd:25 valuntil:1184 useconfig:1009
12018|11|pg_policies|v|schemaname:19 tablename:19 policyname:19 permissive:25 roles:1003 cmd:25 qual:25 with_check:25
13346|13317|applicable_roles|v|grantee:19 role_name:19 is_grantable:1043
13525|13317|table_privileges|v|grantor:19 grantee:19 table_catalog:19 table_schema:19 table_name:19 privilege_type:1043 is_grantable:1043 with_hierarchy:1043
2964|11|pg_db_role_setting|r|setdatabase:26 setrole:26 setconfig:1009
12000|11|pg_roles|v|rolname:19 rolsuper:16 rolinherit:16 rolcreaterole:16 rolcreatedb:16 rolcanlogin:16 rolreplication:16 rolconnlimit:23 rolpassword:25 rolvaliduntil:1184 rolbypassrls:16 rolconfig:1009 oid:26
12038|11|pg_matviews|v|schemaname:19 matviewname:19 matviewowner:19 tablespace:19 hasindexes:16 ispopulated:16 definition:25
12023|11|pg_rules|v|schemaname:19 tablename:19 rulename:19 definition:25
12028|11|pg_views|v|schemaname:19 viewname:19 viewowner:19 definition:25
12033|11|pg_tables|v|schemaname:19 tablename:19 tableowner:19 tablespace:19 hasindexes:16 hasrules:16 hastriggers:16 rowsecurity:16
12043|11|pg_indexes|v|schemaname:19 tablename:19 indexname:19 tablespace:19 indexdef:25
12048|11|pg_sequences|v|schemaname:19 sequencename:19 sequenceowner:19 data_type:2206 start_value:20 min_value:20 max_value:20 increment_by:20 cycle:16 cache_size:20 last_value:20
12073|11|pg_locks|v|locktype:25 database:26 relation:26 page:23 tuple:21 virtualxid:25 transactionid:28 classid:26 objid:26 objsubid:21 virtualtransaction:25 pid:23 mode:25 granted:16 fastpath:16 waitstart:1184
12114|11|pg_hba_file_rules|v|rule_number:23 file_name:25 line_number:23 type:25 database:1009 user_name:1009 address:25 netmask:25 auth_method:25 options:1009 error:25
12090|11|pg_prepared_xacts|v|transaction:28 gid:25 prepared:1184 owner:19 database:19
12095|11|pg_prepared_statements|v|name:25 statement:25 prepare_time:1184 parameter_types:2211 result_types:2211 from_sql:16 generic_plans:20 custom_plans:20
12077|11|pg_cursors|v|name:25 statement:25 is_holdable:16 is_binary:16 is_scrollable:16 creation_time:1184
12099|11|pg_seclabels|v|objoid:26 classoid:26 objsubid:23 objtype:25 objnamespace:26 objname:25 provider:25 label:25
12122|11|pg_timezone_abbrevs|v|abbrev:25 utc_offset:1186 is_dst:16
12126|11|pg_timezone_names|v|name:25 abbrev:25 utc_offset:1186 is_dst:16
12104|11|pg_settings|v|name:25 setting:25 unit:25 category:25 short_desc:25 extra_desc:25 context:25 vartype:25 source:25 min_val:25 max_val:25 enumvals:1009 boot_val:25 reset_val:25 sourcefile:25 sourceline:23 pending_restart:16
12227|11|pg_stat_replication|v|pid:23 usesysid:26 usename:19 application_name:25 client_addr:869 client_hostname:25 client_port:23 backend_start:1184 backend_xmin:28 state:25 sent_lsn:3220 write_lsn:3220 flush_lsn:3220 replay_lsn:3220 write_lag:1186 flush_lag:1186 replay_lag:1186 sync_priority:23 sync_state:25 reply_time:1184
12236|11|pg_stat_wal_receiver|v|pid:23 status:25 receive_start_lsn:3220 receive_start_tli:23 written_lsn:3220 flushed_lsn:3220 received_tli:23 last_msg_send_time:1184 last_msg_receipt_time:1184 latest_end_lsn:3220 latest_end_time:1184 slot_name:25 sender_host:25 sender_port:23 conninfo:25
12266|11|pg_stat_database|v|datid:26 datname:19 numbackends:23 xact_commit:20 xact_rollback:20 blks_read:20 blks_hit:20 tup_returned:20 tup_fetched:20 tup_inserted:20 tup_updated:20 tup_deleted:20 conflicts:20 temp_files:20 temp_bytes:20 deadlocks:20 checksum_failures:20 checksum_last_failure:1184 blk_read_time:701 blk_write_time:701 session_time:701 active_time:701 idle_in_transaction_time:701 sessions:20 sessions_abandoned:20 sessions_fatal:20 sessions_killed:20 stats_reset:1184
12285|11|pg_stat_archiver|v|archived_count:20 last_archived_wal:25 last_archived_time:1184 failed_count:20 last_failed_wal:25 last_failed_time:1184 stats_reset:1184
12249|11|pg_stat_ssl|v|pid:23 ssl:16 version:25 cipher:25 bits:23 client_dn:25 client_serial:1700 issuer_dn:25
12222|11|pg_stat_activity|v|datid:26 datname:19 pid:23 leader_pid:23 usesysid:26 usename:19 application_name:25 client_addr:869 client_hostname:25 client_port:23 backend_start:1184 xact_start:1184 query_start:1184 state_change:1184 wait_event_type:25 wait_event:25 state:25 backend_xid:28 backend_xmin:28 query_id:20 query:25 backend_type:25
13360|13317|character_sets|v|character_set_catalog:19 character_set_schema:19 character_set_name:19 character_repertoire:19 form_of_use:19 default_collate_catalog:19 default_collate_schema:19 default_collate_name:19
13395|13317|column_privileges|v|grantor:19 grantee:19 table_catalog:19 table_schema:19 table_name:19 column_name:19 privilege_type:1043 is_grantable:1043
13370|13317|check_constraints|v|constraint_catalog:19 constraint_schema:19 constraint_name:19 check_clause:1043
13405|13317|columns|v|table_catalog:19 table_schema:19 table_name:19 column_name:19 ordinal_position:23 column_default:1043 is_nullable:1043 data_type:1043 character_maximum_length:23 character_octet_length:23 numeric_precision:23 numeric_precision_radix:23 numeric_scale:23 datetime_precision:23 interval_type:1043 interval_precision:23 character_set_catalog:19 character_set_schema:19 character_set_name:19 collation_catalog:19 collation_schema:19 collation_name:19 domain_catalog:19 domain_schema:19 domain_name:19 udt_catalog:19 udt_schema:19 udt_name:19 scope_catalog:19 scope_schema:19 scope_name:19 maximum_cardinality:23 dtd_identifier:19 is_self_referencing:1043 is_identity:1043 identity_generation:1043 identity_start:1043 identity_increment:1043 identity_maximum:1043 identity_minimum:1043 identity_cycle:1043 is_generated:1043 generation_expression:1043 is_updatable:1043
13410|13317|constraint_column_usage|v|table_catalog:19 table_schema:19 table_name:19 column_name:19 constraint_catalog:19 constraint_schema:19 constraint_name:19
13415|13317|constraint_table_usage|v|table_catalog:19 table_schema:19 table_name:19 constraint_catalog:19 constraint_schema:19 constraint_name:19
13434|13317|enabled_roles|v|role_name:19
13438|13317|key_column_usage|v|constraint_catalog:19 constraint_schema:19 constraint_name:19 table_catalog:19 table_schema:19 table_name:19 column_name:19 ordinal_position:23 position_in_unique_constraint:23
13549|13317|triggers|v|trigger_catalog:19 trigger_schema:19 trigger_name:19 event_manipulation:1043 event_object_catalog:19 event_object_schema:19 event_object_table:19 action_order:23 action_condition:1043 action_statement:1043 action_orientation:1043 action_timing:1043 action_reference_old_table:19 action_reference_new_table:19 action_reference_old_row:19 action_reference_new_row:19 created:1184
13443|13317|parameters|v|specific_catalog:19 specific_schema:19 specific_name:19 ordinal_position:23 parameter_mode:1043 is_result:1043 as_locator:1043 parameter_name:19 data_type:1043 character_maximum_length:23 character_octet_length:23 character_set_catalog:19 character_set_schema:19 character_set_name:19 collation_catalog:19 collation_schema:19 collation_name:19 numeric_precision:23 numeric_precision_radix:23 numeric_scale:23 datetime_precision:23 interval_type:1043 interval_precision:23 udt_catalog:19 udt_schema:19 udt_name:19 scope_catalog:19 scope_schema:19 scope_name:19 maximum_cardinality:23 dtd_identifier:19 parameter_default:1043
13448|13317|referential_constraints|v|constraint_catalog:19 constraint_schema:19 constraint_name:19 unique_constraint_catalog:19 unique_constraint_schema:19 unique_constraint_name:19 match_option:1043 update_rule:1043 delete_rule:1043
13486|13317|routines|v|specific_catalog:19 specific_schema:19 specific_name:19 routine_catalog:19 routine_schema:19 routine_name:19 routine_type:1043 module_catalog:19 module_schema:19 module_name:19 udt_catalog:19 udt_schema:19 udt_name:19 data_type:1043 character_maximum_length:23 character_octet_length:23 character_set_catalog:19 character_set_schema:19 character_set_name:19 collation_catalog:19 collation_schema:19 collation_name:19 numeric_precision:23 numeric_precision_radix:23 numeric_scale:23 datetime_precision:23 interval_type:1043 interval_precision:23 type_udt_catalog:19 type_udt_schema:19 type_udt_name:19 scope_catalog:19 scope_schema:19 scope_name:19 maximum_cardinality:23 dtd_identifier:19 routine_body:1043 routine_definition:1043 external_name:1043 external_language:1043 parameter_style:1043 is_deterministic:1043 sql_data_access:1043 is_null_call:1043 sql_path:1043 schema_level_routine:1043 max_dynamic_result_sets:23 is_user_defined_cast:1043 is_implicitly_invocable:1043 security_type:1043 to_sql_specific_catalog:19 to_sql_specific_schema:19 to_sql_specific_name:19 as_locator:1043 created:1184 last_altered:1184 new_savepoint_level:1043 is_udt_dependent:1043 result_cast_from_data_type:1043 result_cast_as_locator:1043 result_cast_char_max_length:23 result_cast_char_octet_length:23 result_cast_char_set_catalog:19 result_cast_char_set_schema:19 result_cast_char_set_name:19 result_cast_collation_catalog:19 result_cast_collation_schema:19 result_cast_collation_name:19 result_cast_numeric_precision:23 result_cast_numeric_precision_radix:23 result_cast_numeric_scale:23 result_cast_datetime_precision:23 result_cast_interval_type:1043 result_cast_interval_precision:23 result_cast_type_udt_catalog:19 result_cast_type_udt_schema:19 result_cast_type_udt_name:19 result_cast_scope_catalog:19 result_cast_scope_schema:19 result_cast_scope_name:19 result_cast_maximum_cardinality:23 result_cast_dtd_identifier:19
13491|13317|schemata|v|catalog_name:19 schema_name:19 schema_owner:19 default_character_set_catalog:19 default_character_set_schema:19 default_character_set_name:19 sql_path:1043
13495|13317|sequences|v|sequence_catalog:19 sequence_schema:19 sequence_name:19 data_type:1043 numeric_precision:23 numeric_precision_radix:23 numeric_scale:23 start_value:1043 minimum_value:1043 maximum_value:1043 increment:1043 cycle_option:1043
13520|13317|table_constraints|v|constraint_catalog:19 constraint_schema:19 constraint_name:19 table_catalog:19 table_schema:19 table_name:19 constraint_type:1043 is_deferrable:1043 initially_deferred:1043 enforced:1043 nulls_distinct:1043
13530|13317|role_table_grants|v|grantor:19 grantee:19 table_catalog:19 table_schema:19 table_name:19 privilege_type:1043 is_grantable:1043 with_hierarchy:1043
13534|13317|tables|v|table_catalog:19 table_schema:19 table_name:19 table_type:1043 self_referencing_column_name:19 reference_generation:1043 user_defined_type_catalog:19 user_defined_type_schema:19 user_defined_type_name:19 is_insertable_into:1043 is_typed:1043 commit_action:1043
13429|13317|domains|v|domain_catalog:19 domain_schema:19 domain_name:19 data_type:1043 character_maximum_length:23 character_octet_length:23 character_set_catalog:19 character_set_schema:19 character_set_name:19 collation_catalog:19 collation_schema:19 collation_name:19 numeric_precision:23 numeric_precision_radix:23 numeric_scale:23 datetime_precision:23 interval_type:1043 interval_precision:23 domain_default:1043 udt_catalog:19 udt_schema:19 udt_name:19 scope_catalog:19 scope_schema:19 scope_name:19 maximum_cardinality:23 dtd_identifier:19
13592|13317|views|v|table_catalog:19 table_schema:19 table_name:19 view_definition:1043 check_option:1043 is_updatable:1043 is_insertable_into:1043 is_trigger_updatable:1043 is_trigger_deletable:1043 is_trigger_insertable_into:1043";

// OID | name | SQL | kind | category | element | array | length | byval | align | storage | collation | delimiter | input | output
pub const TYPES: &str = "16|bool|boolean|b|B|0|1000|1|t|c|p|0|,|boolin|boolout
17|bytea|bytea|b|U|0|1001|-1|f|i|x|0|,|byteain|byteaout
18|char|\"char\"|b|Z|0|1002|1|t|c|p|0|,|charin|charout
19|name|name|b|S|18|1003|64|f|c|p|950|,|namein|nameout
20|int8|bigint|b|N|0|1016|8|t|d|p|0|,|int8in|int8out
21|int2|smallint|b|N|0|1005|2|t|s|p|0|,|int2in|int2out
22|int2vector|int2vector|b|A|21|1006|-1|f|i|p|0|,|int2vectorin|int2vectorout
23|int4|integer|b|N|0|1007|4|t|i|p|0|,|int4in|int4out
24|regproc|regproc|b|N|0|1008|4|t|i|p|0|,|regprocin|regprocout
25|text|text|b|S|0|1009|-1|f|i|x|100|,|textin|textout
26|oid|oid|b|N|0|1028|4|t|i|p|0|,|oidin|oidout
27|tid|tid|b|U|0|1010|6|f|s|p|0|,|tidin|tidout
28|xid|xid|b|U|0|1011|4|t|i|p|0|,|xidin|xidout
29|cid|cid|b|U|0|1012|4|t|i|p|0|,|cidin|cidout
30|oidvector|oidvector|b|A|26|1013|-1|f|i|p|0|,|oidvectorin|oidvectorout
32|pg_ddl_command|pg_ddl_command|p|P|0|0|8|t|d|p|0|,|pg_ddl_command_in|pg_ddl_command_out
114|json|json|b|U|0|199|-1|f|i|x|0|,|json_in|json_out
142|xml|xml|b|U|0|143|-1|f|i|x|0|,|xml_in|xml_out
143|_xml|xml[]|b|A|142|0|-1|f|i|x|0|,|array_in|array_out
194|pg_node_tree|pg_node_tree|b|Z|0|0|-1|f|i|x|100|,|pg_node_tree_in|pg_node_tree_out
199|_json|json[]|b|A|114|0|-1|f|i|x|0|,|array_in|array_out
210|_pg_type|pg_type[]|b|A|71|0|-1|f|d|x|0|,|array_in|array_out
269|table_am_handler|table_am_handler|p|P|0|0|4|t|i|p|0|,|table_am_handler_in|table_am_handler_out
270|_pg_attribute|pg_attribute[]|b|A|75|0|-1|f|d|x|0|,|array_in|array_out
271|_xid8|xid8[]|b|A|5069|0|-1|f|d|x|0|,|array_in|array_out
272|_pg_proc|pg_proc[]|b|A|81|0|-1|f|d|x|0|,|array_in|array_out
273|_pg_class|pg_class[]|b|A|83|0|-1|f|d|x|0|,|array_in|array_out
325|index_am_handler|index_am_handler|p|P|0|0|4|t|i|p|0|,|index_am_handler_in|index_am_handler_out
600|point|point|b|G|701|1017|16|f|d|p|0|,|point_in|point_out
601|lseg|lseg|b|G|600|1018|32|f|d|p|0|,|lseg_in|lseg_out
602|path|path|b|G|0|1019|-1|f|d|x|0|,|path_in|path_out
603|box|box|b|G|600|1020|32|f|d|p|0|;|box_in|box_out
604|polygon|polygon|b|G|0|1027|-1|f|d|x|0|,|poly_in|poly_out
628|line|line|b|G|701|629|24|f|d|p|0|,|line_in|line_out
629|_line|line[]|b|A|628|0|-1|f|d|x|0|,|array_in|array_out
650|cidr|cidr|b|I|0|651|-1|f|i|m|0|,|cidr_in|cidr_out
651|_cidr|cidr[]|b|A|650|0|-1|f|i|x|0|,|array_in|array_out
700|float4|real|b|N|0|1021|4|t|i|p|0|,|float4in|float4out
701|float8|double precision|b|N|0|1022|8|t|d|p|0|,|float8in|float8out
705|unknown|unknown|p|X|0|0|-2|f|c|p|0|,|unknownin|unknownout
718|circle|circle|b|G|0|719|24|f|d|p|0|,|circle_in|circle_out
719|_circle|circle[]|b|A|718|0|-1|f|d|x|0|,|array_in|array_out
774|macaddr8|macaddr8|b|U|0|775|8|f|i|p|0|,|macaddr8_in|macaddr8_out
775|_macaddr8|macaddr8[]|b|A|774|0|-1|f|i|x|0|,|array_in|array_out
790|money|money|b|N|0|791|8|t|d|p|0|,|cash_in|cash_out
791|_money|money[]|b|A|790|0|-1|f|d|x|0|,|array_in|array_out
829|macaddr|macaddr|b|U|0|1040|6|f|i|p|0|,|macaddr_in|macaddr_out
869|inet|inet|b|I|0|1041|-1|f|i|m|0|,|inet_in|inet_out
1000|_bool|boolean[]|b|A|16|0|-1|f|i|x|0|,|array_in|array_out
1001|_bytea|bytea[]|b|A|17|0|-1|f|i|x|0|,|array_in|array_out
1002|_char|\"char\"[]|b|A|18|0|-1|f|i|x|0|,|array_in|array_out
1003|_name|name[]|b|A|19|0|-1|f|i|x|950|,|array_in|array_out
1005|_int2|smallint[]|b|A|21|0|-1|f|i|x|0|,|array_in|array_out
1006|_int2vector|int2vector[]|b|A|22|0|-1|f|i|x|0|,|array_in|array_out
1007|_int4|integer[]|b|A|23|0|-1|f|i|x|0|,|array_in|array_out
1008|_regproc|regproc[]|b|A|24|0|-1|f|i|x|0|,|array_in|array_out
1009|_text|text[]|b|A|25|0|-1|f|i|x|100|,|array_in|array_out
1010|_tid|tid[]|b|A|27|0|-1|f|i|x|0|,|array_in|array_out
1011|_xid|xid[]|b|A|28|0|-1|f|i|x|0|,|array_in|array_out
1012|_cid|cid[]|b|A|29|0|-1|f|i|x|0|,|array_in|array_out
1013|_oidvector|oidvector[]|b|A|30|0|-1|f|i|x|0|,|array_in|array_out
1014|_bpchar|character[]|b|A|1042|0|-1|f|i|x|100|,|array_in|array_out
1015|_varchar|character varying[]|b|A|1043|0|-1|f|i|x|100|,|array_in|array_out
1016|_int8|bigint[]|b|A|20|0|-1|f|d|x|0|,|array_in|array_out
1017|_point|point[]|b|A|600|0|-1|f|d|x|0|,|array_in|array_out
1018|_lseg|lseg[]|b|A|601|0|-1|f|d|x|0|,|array_in|array_out
1019|_path|path[]|b|A|602|0|-1|f|d|x|0|,|array_in|array_out
1020|_box|box[]|b|A|603|0|-1|f|d|x|0|;|array_in|array_out
1021|_float4|real[]|b|A|700|0|-1|f|i|x|0|,|array_in|array_out
1022|_float8|double precision[]|b|A|701|0|-1|f|d|x|0|,|array_in|array_out
1027|_polygon|polygon[]|b|A|604|0|-1|f|d|x|0|,|array_in|array_out
1028|_oid|oid[]|b|A|26|0|-1|f|i|x|0|,|array_in|array_out
1033|aclitem|aclitem|b|U|0|1034|16|f|d|p|0|,|aclitemin|aclitemout
1034|_aclitem|aclitem[]|b|A|1033|0|-1|f|d|x|0|,|array_in|array_out
1040|_macaddr|macaddr[]|b|A|829|0|-1|f|i|x|0|,|array_in|array_out
1041|_inet|inet[]|b|A|869|0|-1|f|i|x|0|,|array_in|array_out
1042|bpchar|character|b|S|0|1014|-1|f|i|x|100|,|bpcharin|bpcharout
1043|varchar|character varying|b|S|0|1015|-1|f|i|x|100|,|varcharin|varcharout
1082|date|date|b|D|0|1182|4|t|i|p|0|,|date_in|date_out
1083|time|time without time zone|b|D|0|1183|8|t|d|p|0|,|time_in|time_out
1114|timestamp|timestamp without time zone|b|D|0|1115|8|t|d|p|0|,|timestamp_in|timestamp_out
1115|_timestamp|timestamp without time zone[]|b|A|1114|0|-1|f|d|x|0|,|array_in|array_out
1182|_date|date[]|b|A|1082|0|-1|f|i|x|0|,|array_in|array_out
1183|_time|time without time zone[]|b|A|1083|0|-1|f|d|x|0|,|array_in|array_out
1184|timestamptz|timestamp with time zone|b|D|0|1185|8|t|d|p|0|,|timestamptz_in|timestamptz_out
1185|_timestamptz|timestamp with time zone[]|b|A|1184|0|-1|f|d|x|0|,|array_in|array_out
1186|interval|interval|b|T|0|1187|16|f|d|p|0|,|interval_in|interval_out
1187|_interval|interval[]|b|A|1186|0|-1|f|d|x|0|,|array_in|array_out
1231|_numeric|numeric[]|b|A|1700|0|-1|f|i|x|0|,|array_in|array_out
1263|_cstring|cstring[]|b|A|2275|0|-1|f|i|x|0|,|array_in|array_out
1266|timetz|time with time zone|b|D|0|1270|12|f|d|p|0|,|timetz_in|timetz_out
1270|_timetz|time with time zone[]|b|A|1266|0|-1|f|d|x|0|,|array_in|array_out
1560|bit|bit|b|V|0|1561|-1|f|i|x|0|,|bit_in|bit_out
1561|_bit|bit[]|b|A|1560|0|-1|f|i|x|0|,|array_in|array_out
1562|varbit|bit varying|b|V|0|1563|-1|f|i|x|0|,|varbit_in|varbit_out
1563|_varbit|bit varying[]|b|A|1562|0|-1|f|i|x|0|,|array_in|array_out
1700|numeric|numeric|b|N|0|1231|-1|f|i|m|0|,|numeric_in|numeric_out
1790|refcursor|refcursor|b|U|0|2201|-1|f|i|x|0|,|textin|textout
2201|_refcursor|refcursor[]|b|A|1790|0|-1|f|i|x|0|,|array_in|array_out
2202|regprocedure|regprocedure|b|N|0|2207|4|t|i|p|0|,|regprocedurein|regprocedureout
2203|regoper|regoper|b|N|0|2208|4|t|i|p|0|,|regoperin|regoperout
2204|regoperator|regoperator|b|N|0|2209|4|t|i|p|0|,|regoperatorin|regoperatorout
2205|regclass|regclass|b|N|0|2210|4|t|i|p|0|,|regclassin|regclassout
2206|regtype|regtype|b|N|0|2211|4|t|i|p|0|,|regtypein|regtypeout
2207|_regprocedure|regprocedure[]|b|A|2202|0|-1|f|i|x|0|,|array_in|array_out
2208|_regoper|regoper[]|b|A|2203|0|-1|f|i|x|0|,|array_in|array_out
2209|_regoperator|regoperator[]|b|A|2204|0|-1|f|i|x|0|,|array_in|array_out
2210|_regclass|regclass[]|b|A|2205|0|-1|f|i|x|0|,|array_in|array_out
2211|_regtype|regtype[]|b|A|2206|0|-1|f|i|x|0|,|array_in|array_out
2249|record|record|p|P|0|2287|-1|f|d|x|0|,|record_in|record_out
2275|cstring|cstring|p|P|0|1263|-2|f|c|p|0|,|cstring_in|cstring_out
2276|any|\"any\"|p|P|0|0|4|t|i|p|0|,|any_in|any_out
2277|anyarray|anyarray|p|P|0|0|-1|f|d|x|0|,|anyarray_in|anyarray_out
2278|void|void|p|P|0|0|4|t|i|p|0|,|void_in|void_out
2279|trigger|trigger|p|P|0|0|4|t|i|p|0|,|trigger_in|trigger_out
2280|language_handler|language_handler|p|P|0|0|4|t|i|p|0|,|language_handler_in|language_handler_out
2281|internal|internal|p|P|0|0|8|t|d|p|0|,|internal_in|internal_out
2283|anyelement|anyelement|p|P|0|0|4|t|i|p|0|,|anyelement_in|anyelement_out
2287|_record|record[]|p|P|2249|0|-1|f|d|x|0|,|array_in|array_out
2776|anynonarray|anynonarray|p|P|0|0|4|t|i|p|0|,|anynonarray_in|anynonarray_out
2949|_txid_snapshot|txid_snapshot[]|b|A|2970|0|-1|f|d|x|0|,|array_in|array_out
2950|uuid|uuid|b|U|0|2951|16|f|c|p|0|,|uuid_in|uuid_out
2951|_uuid|uuid[]|b|A|2950|0|-1|f|i|x|0|,|array_in|array_out
2970|txid_snapshot|txid_snapshot|b|U|0|2949|-1|f|d|x|0|,|txid_snapshot_in|txid_snapshot_out
3115|fdw_handler|fdw_handler|p|P|0|0|4|t|i|p|0|,|fdw_handler_in|fdw_handler_out
3220|pg_lsn|pg_lsn|b|U|0|3221|8|t|d|p|0|,|pg_lsn_in|pg_lsn_out
3221|_pg_lsn|pg_lsn[]|b|A|3220|0|-1|f|d|x|0|,|array_in|array_out
3310|tsm_handler|tsm_handler|p|P|0|0|4|t|i|p|0|,|tsm_handler_in|tsm_handler_out
3361|pg_ndistinct|pg_ndistinct|b|Z|0|0|-1|f|i|x|100|,|pg_ndistinct_in|pg_ndistinct_out
3402|pg_dependencies|pg_dependencies|b|Z|0|0|-1|f|i|x|100|,|pg_dependencies_in|pg_dependencies_out
3500|anyenum|anyenum|p|P|0|0|4|t|i|p|0|,|anyenum_in|anyenum_out
3614|tsvector|tsvector|b|U|0|3643|-1|f|i|x|0|,|tsvectorin|tsvectorout
3615|tsquery|tsquery|b|U|0|3645|-1|f|i|p|0|,|tsqueryin|tsqueryout
3642|gtsvector|gtsvector|b|U|0|3644|-1|f|i|p|0|,|gtsvectorin|gtsvectorout
3643|_tsvector|tsvector[]|b|A|3614|0|-1|f|i|x|0|,|array_in|array_out
3644|_gtsvector|gtsvector[]|b|A|3642|0|-1|f|i|x|0|,|array_in|array_out
3645|_tsquery|tsquery[]|b|A|3615|0|-1|f|i|x|0|,|array_in|array_out
3734|regconfig|regconfig|b|N|0|3735|4|t|i|p|0|,|regconfigin|regconfigout
3735|_regconfig|regconfig[]|b|A|3734|0|-1|f|i|x|0|,|array_in|array_out
3769|regdictionary|regdictionary|b|N|0|3770|4|t|i|p|0|,|regdictionaryin|regdictionaryout
3770|_regdictionary|regdictionary[]|b|A|3769|0|-1|f|i|x|0|,|array_in|array_out
3802|jsonb|jsonb|b|U|0|3807|-1|f|i|x|0|,|jsonb_in|jsonb_out
3807|_jsonb|jsonb[]|b|A|3802|0|-1|f|i|x|0|,|array_in|array_out
3831|anyrange|anyrange|p|P|0|0|-1|f|d|x|0|,|anyrange_in|anyrange_out
3838|event_trigger|event_trigger|p|P|0|0|4|t|i|p|0|,|event_trigger_in|event_trigger_out
3904|int4range|int4range|r|R|0|3905|-1|f|i|x|0|,|range_in|range_out
3905|_int4range|int4range[]|b|A|3904|0|-1|f|i|x|0|,|array_in|array_out
3906|numrange|numrange|r|R|0|3907|-1|f|i|x|0|,|range_in|range_out
3907|_numrange|numrange[]|b|A|3906|0|-1|f|i|x|0|,|array_in|array_out
3908|tsrange|tsrange|r|R|0|3909|-1|f|d|x|0|,|range_in|range_out
3909|_tsrange|tsrange[]|b|A|3908|0|-1|f|d|x|0|,|array_in|array_out
3910|tstzrange|tstzrange|r|R|0|3911|-1|f|d|x|0|,|range_in|range_out
3911|_tstzrange|tstzrange[]|b|A|3910|0|-1|f|d|x|0|,|array_in|array_out
3912|daterange|daterange|r|R|0|3913|-1|f|i|x|0|,|range_in|range_out
3913|_daterange|daterange[]|b|A|3912|0|-1|f|i|x|0|,|array_in|array_out
3926|int8range|int8range|r|R|0|3927|-1|f|d|x|0|,|range_in|range_out
3927|_int8range|int8range[]|b|A|3926|0|-1|f|d|x|0|,|array_in|array_out
4072|jsonpath|jsonpath|b|U|0|4073|-1|f|i|x|0|,|jsonpath_in|jsonpath_out
4073|_jsonpath|jsonpath[]|b|A|4072|0|-1|f|i|x|0|,|array_in|array_out
4089|regnamespace|regnamespace|b|N|0|4090|4|t|i|p|0|,|regnamespacein|regnamespaceout
4090|_regnamespace|regnamespace[]|b|A|4089|0|-1|f|i|x|0|,|array_in|array_out
4096|regrole|regrole|b|N|0|4097|4|t|i|p|0|,|regrolein|regroleout
4097|_regrole|regrole[]|b|A|4096|0|-1|f|i|x|0|,|array_in|array_out
4191|regcollation|regcollation|b|N|0|4192|4|t|i|p|0|,|regcollationin|regcollationout
4192|_regcollation|regcollation[]|b|A|4191|0|-1|f|i|x|0|,|array_in|array_out
4451|int4multirange|int4multirange|m|R|0|6150|-1|f|i|x|0|,|multirange_in|multirange_out
4532|nummultirange|nummultirange|m|R|0|6151|-1|f|i|x|0|,|multirange_in|multirange_out
4533|tsmultirange|tsmultirange|m|R|0|6152|-1|f|d|x|0|,|multirange_in|multirange_out
4534|tstzmultirange|tstzmultirange|m|R|0|6153|-1|f|d|x|0|,|multirange_in|multirange_out
4535|datemultirange|datemultirange|m|R|0|6155|-1|f|i|x|0|,|multirange_in|multirange_out
4536|int8multirange|int8multirange|m|R|0|6157|-1|f|d|x|0|,|multirange_in|multirange_out
4537|anymultirange|anymultirange|p|P|0|0|-1|f|d|x|0|,|anymultirange_in|anymultirange_out
4538|anycompatiblemultirange|anycompatiblemultirange|p|P|0|0|-1|f|d|x|0|,|anycompatiblemultirange_in|anycompatiblemultirange_out
4600|pg_brin_bloom_summary|pg_brin_bloom_summary|b|Z|0|0|-1|f|i|x|100|,|brin_bloom_summary_in|brin_bloom_summary_out
4601|pg_brin_minmax_multi_summary|pg_brin_minmax_multi_summary|b|Z|0|0|-1|f|i|x|100|,|brin_minmax_multi_summary_in|brin_minmax_multi_summary_out
5017|pg_mcv_list|pg_mcv_list|b|Z|0|0|-1|f|i|x|100|,|pg_mcv_list_in|pg_mcv_list_out
5038|pg_snapshot|pg_snapshot|b|U|0|5039|-1|f|d|x|0|,|pg_snapshot_in|pg_snapshot_out
5039|_pg_snapshot|pg_snapshot[]|b|A|5038|0|-1|f|d|x|0|,|array_in|array_out
5069|xid8|xid8|b|U|0|271|8|t|d|p|0|,|xid8in|xid8out
5077|anycompatible|anycompatible|p|P|0|0|4|t|i|p|0|,|anycompatible_in|anycompatible_out
5078|anycompatiblearray|anycompatiblearray|p|P|0|0|-1|f|d|x|0|,|anycompatiblearray_in|anycompatiblearray_out
5079|anycompatiblenonarray|anycompatiblenonarray|p|P|0|0|4|t|i|p|0|,|anycompatiblenonarray_in|anycompatiblenonarray_out
5080|anycompatiblerange|anycompatiblerange|p|P|0|0|-1|f|d|x|0|,|anycompatiblerange_in|anycompatiblerange_out
6150|_int4multirange|int4multirange[]|b|A|4451|0|-1|f|i|x|0|,|array_in|array_out
6151|_nummultirange|nummultirange[]|b|A|4532|0|-1|f|i|x|0|,|array_in|array_out
6152|_tsmultirange|tsmultirange[]|b|A|4533|0|-1|f|d|x|0|,|array_in|array_out
6153|_tstzmultirange|tstzmultirange[]|b|A|4534|0|-1|f|d|x|0|,|array_in|array_out
6155|_datemultirange|datemultirange[]|b|A|4535|0|-1|f|i|x|0|,|array_in|array_out
6157|_int8multirange|int8multirange[]|b|A|4536|0|-1|f|d|x|0|,|array_in|array_out
10000|_pg_attrdef|pg_attrdef[]|b|A|10001|0|-1|f|d|x|0|,|array_in|array_out
10002|_pg_constraint|pg_constraint[]|b|A|10003|0|-1|f|d|x|0|,|array_in|array_out
10004|_pg_inherits|pg_inherits[]|b|A|10005|0|-1|f|d|x|0|,|array_in|array_out
10006|_pg_index|pg_index[]|b|A|10007|0|-1|f|d|x|0|,|array_in|array_out
10008|_pg_operator|pg_operator[]|b|A|10009|0|-1|f|d|x|0|,|array_in|array_out
10010|_pg_opfamily|pg_opfamily[]|b|A|10011|0|-1|f|d|x|0|,|array_in|array_out
10012|_pg_opclass|pg_opclass[]|b|A|10013|0|-1|f|d|x|0|,|array_in|array_out
10014|_pg_am|pg_am[]|b|A|10015|0|-1|f|d|x|0|,|array_in|array_out
10016|_pg_amop|pg_amop[]|b|A|10017|0|-1|f|d|x|0|,|array_in|array_out
10018|_pg_amproc|pg_amproc[]|b|A|10019|0|-1|f|d|x|0|,|array_in|array_out
10020|_pg_language|pg_language[]|b|A|10021|0|-1|f|d|x|0|,|array_in|array_out
10022|_pg_largeobject_metadata|pg_largeobject_metadata[]|b|A|10023|0|-1|f|d|x|0|,|array_in|array_out
10024|_pg_largeobject|pg_largeobject[]|b|A|10025|0|-1|f|d|x|0|,|array_in|array_out
10026|_pg_aggregate|pg_aggregate[]|b|A|10027|0|-1|f|d|x|0|,|array_in|array_out
10028|_pg_statistic|pg_statistic[]|b|A|10029|0|-1|f|d|x|0|,|array_in|array_out
10030|_pg_statistic_ext|pg_statistic_ext[]|b|A|10031|0|-1|f|d|x|0|,|array_in|array_out
10032|_pg_statistic_ext_data|pg_statistic_ext_data[]|b|A|10033|0|-1|f|d|x|0|,|array_in|array_out
10034|_pg_rewrite|pg_rewrite[]|b|A|10035|0|-1|f|d|x|0|,|array_in|array_out
10036|_pg_trigger|pg_trigger[]|b|A|10037|0|-1|f|d|x|0|,|array_in|array_out
10038|_pg_event_trigger|pg_event_trigger[]|b|A|10039|0|-1|f|d|x|0|,|array_in|array_out
10040|_pg_description|pg_description[]|b|A|10041|0|-1|f|d|x|0|,|array_in|array_out
10042|_pg_cast|pg_cast[]|b|A|10043|0|-1|f|d|x|0|,|array_in|array_out
10044|_pg_enum|pg_enum[]|b|A|10045|0|-1|f|d|x|0|,|array_in|array_out
10046|_pg_namespace|pg_namespace[]|b|A|10047|0|-1|f|d|x|0|,|array_in|array_out
10048|_pg_conversion|pg_conversion[]|b|A|10049|0|-1|f|d|x|0|,|array_in|array_out
10050|_pg_depend|pg_depend[]|b|A|10051|0|-1|f|d|x|0|,|array_in|array_out
10052|_pg_database|pg_database[]|b|A|1248|0|-1|f|d|x|0|,|array_in|array_out
10053|_pg_db_role_setting|pg_db_role_setting[]|b|A|10054|0|-1|f|d|x|0|,|array_in|array_out
10055|_pg_tablespace|pg_tablespace[]|b|A|10056|0|-1|f|d|x|0|,|array_in|array_out
10057|_pg_authid|pg_authid[]|b|A|2842|0|-1|f|d|x|0|,|array_in|array_out
10058|_pg_auth_members|pg_auth_members[]|b|A|2843|0|-1|f|d|x|0|,|array_in|array_out
10059|_pg_shdepend|pg_shdepend[]|b|A|10060|0|-1|f|d|x|0|,|array_in|array_out
10061|_pg_shdescription|pg_shdescription[]|b|A|10062|0|-1|f|d|x|0|,|array_in|array_out
10063|_pg_ts_config|pg_ts_config[]|b|A|10064|0|-1|f|d|x|0|,|array_in|array_out
10065|_pg_ts_config_map|pg_ts_config_map[]|b|A|10066|0|-1|f|d|x|0|,|array_in|array_out
10067|_pg_ts_dict|pg_ts_dict[]|b|A|10068|0|-1|f|d|x|0|,|array_in|array_out
10069|_pg_ts_parser|pg_ts_parser[]|b|A|10070|0|-1|f|d|x|0|,|array_in|array_out
10071|_pg_ts_template|pg_ts_template[]|b|A|10072|0|-1|f|d|x|0|,|array_in|array_out
10073|_pg_extension|pg_extension[]|b|A|10074|0|-1|f|d|x|0|,|array_in|array_out
10075|_pg_foreign_data_wrapper|pg_foreign_data_wrapper[]|b|A|10076|0|-1|f|d|x|0|,|array_in|array_out
10077|_pg_foreign_server|pg_foreign_server[]|b|A|10078|0|-1|f|d|x|0|,|array_in|array_out
10079|_pg_user_mapping|pg_user_mapping[]|b|A|10080|0|-1|f|d|x|0|,|array_in|array_out
10081|_pg_foreign_table|pg_foreign_table[]|b|A|10082|0|-1|f|d|x|0|,|array_in|array_out
10083|_pg_policy|pg_policy[]|b|A|10084|0|-1|f|d|x|0|,|array_in|array_out
10085|_pg_replication_origin|pg_replication_origin[]|b|A|10086|0|-1|f|d|x|0|,|array_in|array_out
10087|_pg_default_acl|pg_default_acl[]|b|A|10088|0|-1|f|d|x|0|,|array_in|array_out
10089|_pg_init_privs|pg_init_privs[]|b|A|10090|0|-1|f|d|x|0|,|array_in|array_out
10091|_pg_seclabel|pg_seclabel[]|b|A|10092|0|-1|f|d|x|0|,|array_in|array_out
10093|_pg_shseclabel|pg_shseclabel[]|b|A|4066|0|-1|f|d|x|0|,|array_in|array_out
10094|_pg_collation|pg_collation[]|b|A|10095|0|-1|f|d|x|0|,|array_in|array_out
10096|_pg_parameter_acl|pg_parameter_acl[]|b|A|10097|0|-1|f|d|x|0|,|array_in|array_out
10098|_pg_partitioned_table|pg_partitioned_table[]|b|A|10099|0|-1|f|d|x|0|,|array_in|array_out
10100|_pg_range|pg_range[]|b|A|10101|0|-1|f|d|x|0|,|array_in|array_out
10102|_pg_transform|pg_transform[]|b|A|10103|0|-1|f|d|x|0|,|array_in|array_out
10104|_pg_sequence|pg_sequence[]|b|A|10105|0|-1|f|d|x|0|,|array_in|array_out
10106|_pg_publication|pg_publication[]|b|A|10107|0|-1|f|d|x|0|,|array_in|array_out
10108|_pg_publication_namespace|pg_publication_namespace[]|b|A|10109|0|-1|f|d|x|0|,|array_in|array_out
10110|_pg_publication_rel|pg_publication_rel[]|b|A|10111|0|-1|f|d|x|0|,|array_in|array_out
10112|_pg_subscription|pg_subscription[]|b|A|6101|0|-1|f|d|x|0|,|array_in|array_out
10113|_pg_subscription_rel|pg_subscription_rel[]|b|A|10114|0|-1|f|d|x|0|,|array_in|array_out
12001|_pg_roles|pg_roles[]|b|A|12002|0|-1|f|d|x|0|,|array_in|array_out
12006|_pg_shadow|pg_shadow[]|b|A|12007|0|-1|f|d|x|0|,|array_in|array_out
12011|_pg_group|pg_group[]|b|A|12012|0|-1|f|d|x|0|,|array_in|array_out
12015|_pg_user|pg_user[]|b|A|12016|0|-1|f|d|x|0|,|array_in|array_out
12019|_pg_policies|pg_policies[]|b|A|12020|0|-1|f|d|x|0|,|array_in|array_out
12024|_pg_rules|pg_rules[]|b|A|12025|0|-1|f|d|x|0|,|array_in|array_out
12029|_pg_views|pg_views[]|b|A|12030|0|-1|f|d|x|0|,|array_in|array_out
12034|_pg_tables|pg_tables[]|b|A|12035|0|-1|f|d|x|0|,|array_in|array_out
12039|_pg_matviews|pg_matviews[]|b|A|12040|0|-1|f|d|x|0|,|array_in|array_out
12044|_pg_indexes|pg_indexes[]|b|A|12045|0|-1|f|d|x|0|,|array_in|array_out
12049|_pg_sequences|pg_sequences[]|b|A|12050|0|-1|f|d|x|0|,|array_in|array_out
12054|_pg_stats|pg_stats[]|b|A|12055|0|-1|f|d|x|0|,|array_in|array_out
12059|_pg_stats_ext|pg_stats_ext[]|b|A|12060|0|-1|f|d|x|0|,|array_in|array_out
12064|_pg_stats_ext_exprs|pg_stats_ext_exprs[]|b|A|12065|0|-1|f|d|x|0|,|array_in|array_out
12069|_pg_publication_tables|pg_publication_tables[]|b|A|12070|0|-1|f|d|x|0|,|array_in|array_out
12074|_pg_locks|pg_locks[]|b|A|12075|0|-1|f|d|x|0|,|array_in|array_out
12078|_pg_cursors|pg_cursors[]|b|A|12079|0|-1|f|d|x|0|,|array_in|array_out
12082|_pg_available_extensions|pg_available_extensions[]|b|A|12083|0|-1|f|d|x|0|,|array_in|array_out
12086|_pg_available_extension_versions|pg_available_extension_versions[]|b|A|12087|0|-1|f|d|x|0|,|array_in|array_out
12091|_pg_prepared_xacts|pg_prepared_xacts[]|b|A|12092|0|-1|f|d|x|0|,|array_in|array_out
12096|_pg_prepared_statements|pg_prepared_statements[]|b|A|12097|0|-1|f|d|x|0|,|array_in|array_out
12100|_pg_seclabels|pg_seclabels[]|b|A|12101|0|-1|f|d|x|0|,|array_in|array_out
12105|_pg_settings|pg_settings[]|b|A|12106|0|-1|f|d|x|0|,|array_in|array_out
12111|_pg_file_settings|pg_file_settings[]|b|A|12112|0|-1|f|d|x|0|,|array_in|array_out
12115|_pg_hba_file_rules|pg_hba_file_rules[]|b|A|12116|0|-1|f|d|x|0|,|array_in|array_out
12119|_pg_ident_file_mappings|pg_ident_file_mappings[]|b|A|12120|0|-1|f|d|x|0|,|array_in|array_out
12123|_pg_timezone_abbrevs|pg_timezone_abbrevs[]|b|A|12124|0|-1|f|d|x|0|,|array_in|array_out
12127|_pg_timezone_names|pg_timezone_names[]|b|A|12128|0|-1|f|d|x|0|,|array_in|array_out
12131|_pg_config|pg_config[]|b|A|12132|0|-1|f|d|x|0|,|array_in|array_out
12135|_pg_shmem_allocations|pg_shmem_allocations[]|b|A|12136|0|-1|f|d|x|0|,|array_in|array_out
12139|_pg_backend_memory_contexts|pg_backend_memory_contexts[]|b|A|12140|0|-1|f|d|x|0|,|array_in|array_out
12143|_pg_stat_all_tables|pg_stat_all_tables[]|b|A|12144|0|-1|f|d|x|0|,|array_in|array_out
12148|_pg_stat_xact_all_tables|pg_stat_xact_all_tables[]|b|A|12149|0|-1|f|d|x|0|,|array_in|array_out
12153|_pg_stat_sys_tables|pg_stat_sys_tables[]|b|A|12154|0|-1|f|d|x|0|,|array_in|array_out
12158|_pg_stat_xact_sys_tables|pg_stat_xact_sys_tables[]|b|A|12159|0|-1|f|d|x|0|,|array_in|array_out
12162|_pg_stat_user_tables|pg_stat_user_tables[]|b|A|12163|0|-1|f|d|x|0|,|array_in|array_out
12167|_pg_stat_xact_user_tables|pg_stat_xact_user_tables[]|b|A|12168|0|-1|f|d|x|0|,|array_in|array_out
12171|_pg_statio_all_tables|pg_statio_all_tables[]|b|A|12172|0|-1|f|d|x|0|,|array_in|array_out
12176|_pg_statio_sys_tables|pg_statio_sys_tables[]|b|A|12177|0|-1|f|d|x|0|,|array_in|array_out
12180|_pg_statio_user_tables|pg_statio_user_tables[]|b|A|12181|0|-1|f|d|x|0|,|array_in|array_out
12184|_pg_stat_all_indexes|pg_stat_all_indexes[]|b|A|12185|0|-1|f|d|x|0|,|array_in|array_out
12189|_pg_stat_sys_indexes|pg_stat_sys_indexes[]|b|A|12190|0|-1|f|d|x|0|,|array_in|array_out
12193|_pg_stat_user_indexes|pg_stat_user_indexes[]|b|A|12194|0|-1|f|d|x|0|,|array_in|array_out
12197|_pg_statio_all_indexes|pg_statio_all_indexes[]|b|A|12198|0|-1|f|d|x|0|,|array_in|array_out
12202|_pg_statio_sys_indexes|pg_statio_sys_indexes[]|b|A|12203|0|-1|f|d|x|0|,|array_in|array_out
12206|_pg_statio_user_indexes|pg_statio_user_indexes[]|b|A|12207|0|-1|f|d|x|0|,|array_in|array_out
12210|_pg_statio_all_sequences|pg_statio_all_sequences[]|b|A|12211|0|-1|f|d|x|0|,|array_in|array_out
12215|_pg_statio_sys_sequences|pg_statio_sys_sequences[]|b|A|12216|0|-1|f|d|x|0|,|array_in|array_out
12219|_pg_statio_user_sequences|pg_statio_user_sequences[]|b|A|12220|0|-1|f|d|x|0|,|array_in|array_out
12223|_pg_stat_activity|pg_stat_activity[]|b|A|12224|0|-1|f|d|x|0|,|array_in|array_out
12228|_pg_stat_replication|pg_stat_replication[]|b|A|12229|0|-1|f|d|x|0|,|array_in|array_out
12233|_pg_stat_slru|pg_stat_slru[]|b|A|12234|0|-1|f|d|x|0|,|array_in|array_out
12237|_pg_stat_wal_receiver|pg_stat_wal_receiver[]|b|A|12238|0|-1|f|d|x|0|,|array_in|array_out
12241|_pg_stat_recovery_prefetch|pg_stat_recovery_prefetch[]|b|A|12242|0|-1|f|d|x|0|,|array_in|array_out
12245|_pg_stat_subscription|pg_stat_subscription[]|b|A|12246|0|-1|f|d|x|0|,|array_in|array_out
12250|_pg_stat_ssl|pg_stat_ssl[]|b|A|12251|0|-1|f|d|x|0|,|array_in|array_out
12254|_pg_stat_gssapi|pg_stat_gssapi[]|b|A|12255|0|-1|f|d|x|0|,|array_in|array_out
12258|_pg_replication_slots|pg_replication_slots[]|b|A|12259|0|-1|f|d|x|0|,|array_in|array_out
12263|_pg_stat_replication_slots|pg_stat_replication_slots[]|b|A|12264|0|-1|f|d|x|0|,|array_in|array_out
12267|_pg_stat_database|pg_stat_database[]|b|A|12268|0|-1|f|d|x|0|,|array_in|array_out
12272|_pg_stat_database_conflicts|pg_stat_database_conflicts[]|b|A|12273|0|-1|f|d|x|0|,|array_in|array_out
12276|_pg_stat_user_functions|pg_stat_user_functions[]|b|A|12277|0|-1|f|d|x|0|,|array_in|array_out
12281|_pg_stat_xact_user_functions|pg_stat_xact_user_functions[]|b|A|12282|0|-1|f|d|x|0|,|array_in|array_out
12286|_pg_stat_archiver|pg_stat_archiver[]|b|A|12287|0|-1|f|d|x|0|,|array_in|array_out
12290|_pg_stat_bgwriter|pg_stat_bgwriter[]|b|A|12291|0|-1|f|d|x|0|,|array_in|array_out
12294|_pg_stat_checkpointer|pg_stat_checkpointer[]|b|A|12295|0|-1|f|d|x|0|,|array_in|array_out
12298|_pg_stat_io|pg_stat_io[]|b|A|12299|0|-1|f|d|x|0|,|array_in|array_out
12302|_pg_stat_wal|pg_stat_wal[]|b|A|12303|0|-1|f|d|x|0|,|array_in|array_out
12306|_pg_stat_progress_analyze|pg_stat_progress_analyze[]|b|A|12307|0|-1|f|d|x|0|,|array_in|array_out
12311|_pg_stat_progress_vacuum|pg_stat_progress_vacuum[]|b|A|12312|0|-1|f|d|x|0|,|array_in|array_out
12316|_pg_stat_progress_cluster|pg_stat_progress_cluster[]|b|A|12317|0|-1|f|d|x|0|,|array_in|array_out
12321|_pg_stat_progress_create_index|pg_stat_progress_create_index[]|b|A|12322|0|-1|f|d|x|0|,|array_in|array_out
12326|_pg_stat_progress_basebackup|pg_stat_progress_basebackup[]|b|A|12327|0|-1|f|d|x|0|,|array_in|array_out
12330|_pg_stat_progress_copy|pg_stat_progress_copy[]|b|A|12331|0|-1|f|d|x|0|,|array_in|array_out
12335|_pg_user_mappings|pg_user_mappings[]|b|A|12336|0|-1|f|d|x|0|,|array_in|array_out
12340|_pg_replication_origin_status|pg_replication_origin_status[]|b|A|12341|0|-1|f|d|x|0|,|array_in|array_out
12344|_pg_stat_subscription_stats|pg_stat_subscription_stats[]|b|A|12345|0|-1|f|d|x|0|,|array_in|array_out
12348|_pg_wait_events|pg_wait_events[]|b|A|12349|0|-1|f|d|x|0|,|array_in|array_out";

// OID | name | arguments | result | kind | volatility | strict | set | symbol
pub const PROCS: &str = "78|char|23|18|f|i|t|f|i4tochar
89|version||25|f|s|t|f|pgsql_version
400|hashtext|25|23|f|i|t|f|hashtext
425|hashint4extended|23 20|20|f|i|t|f|hashint4extended
442|hashint8extended|20 20|20|f|i|t|f|hashint8extended
448|hashtextextended|25 20|20|f|i|t|f|hashtextextended
450|hashint4|23|23|f|i|t|f|hashint4
715|lo_create|26|26|f|v|t|f|be_lo_create
764|lo_import|25|26|f|v|t|f|be_lo_import
765|lo_export|26 25|23|f|v|t|f|be_lo_export
767|lo_import|25 26|26|f|v|t|f|be_lo_import_with_oid
949|hashint8|20|23|f|i|t|f|hashint8
952|lo_open|26 23|23|f|v|t|f|be_lo_open
953|lo_close|23|23|f|v|t|f|be_lo_close
954|loread|23 23|17|f|v|t|f|be_loread
955|lowrite|23 17|23|f|v|t|f|be_lowrite
956|lo_lseek|23 23 23|23|f|v|t|f|be_lo_lseek
957|lo_creat|23|26|f|v|t|f|be_lo_creat
958|lo_tell|23|23|f|v|t|f|be_lo_tell
964|lo_unlink|26|23|f|v|t|f|be_lo_unlink
1004|lo_truncate|23 23|23|f|v|t|f|be_lo_truncate
1662|pg_get_triggerdef|26|25|f|s|t|f|pg_get_triggerdef
2098|pg_get_functiondef|26|25|f|s|t|f|pg_get_functiondef
2162|pg_get_function_arguments|26|25|f|s|t|f|pg_get_function_arguments
2165|pg_get_function_result|26|25|f|s|t|f|pg_get_function_result
2232|pg_get_function_identity_arguments|26|25|f|s|t|f|pg_get_function_identity_arguments
2730|pg_get_triggerdef|26 16|25|f|s|t|f|pg_get_triggerdef_ext
3170|lo_lseek64|23 20 23|20|f|v|t|f|be_lo_lseek64
3171|lo_tell64|23|20|f|v|t|f|be_lo_tell64
3172|lo_truncate64|23 20|23|f|v|t|f|be_lo_truncate64
3457|lo_from_bytea|26 17|26|f|v|t|f|be_lo_from_bytea
3458|lo_get|26|17|f|v|t|f|be_lo_get
3459|lo_get|26 20 23|17|f|v|t|f|be_lo_get_fragment
3460|lo_put|26 20 17|2278|f|v|t|f|be_lo_put
3914|int4range_canonical|3904|3904|f|i|t|f|int4range_canonical
3915|daterange_canonical|3912|3912|f|i|t|f|daterange_canonical
3922|int4range_subdiff|23 23|701|f|i|t|f|int4range_subdiff
3923|int8range_subdiff|20 20|701|f|i|t|f|int8range_subdiff
3924|numrange_subdiff|1700 1700|701|f|i|t|f|numrange_subdiff
3925|daterange_subdiff|1082 1082|701|f|i|t|f|daterange_subdiff
3928|int8range_canonical|3926|3926|f|i|t|f|int8range_canonical
3929|tsrange_subdiff|1114 1114|701|f|i|t|f|tsrange_subdiff
3930|tstzrange_subdiff|1184 1184|701|f|i|t|f|tstzrange_subdiff
6197|pg_get_function_sqlbody|26|25|f|s|t|f|pg_get_function_sqlbody
320|width_bucket|701 701 701 23|23|f|i|t|f|width_bucket_float8
669|varchar|1043 23 16|1043|f|i|t|f|varchar
753|trunc|829|829|f|i|t|f|macaddr_trunc
849|position|25 25|23|f|i|t|f|textpos
861|current_database||19|f|s|t|f|current_database
868|strpos|25 25|23|f|i|t|f|textpos
870|lower|25|25|f|i|t|f|lower
871|upper|25|25|f|i|t|f|upper
872|initcap|25|25|f|i|t|f|initcap
873|lpad|25 23 25|25|f|i|t|f|lpad
874|rpad|25 23 25|25|f|i|t|f|rpad
875|ltrim|25 25|25|f|i|t|f|ltrim
876|rtrim|25 25|25|f|i|t|f|rtrim
877|substr|25 23 23|25|f|i|t|f|text_substr
879|lpad|25 23|25|f|i|t|f|
880|rpad|25 23|25|f|i|t|f|
881|ltrim|25|25|f|i|t|f|ltrim1
882|rtrim|25|25|f|i|t|f|rtrim1
883|substr|25 23|25|f|i|t|f|text_substr_no_len
884|btrim|25 25|25|f|i|t|f|btrim
885|btrim|25|25|f|i|t|f|btrim1
936|substring|25 23 23|25|f|i|t|f|text_substr
937|substring|25 23|25|f|i|t|f|text_substr_no_len
938|generate_series|1114 1114 1186|1114|f|i|t|t|generate_series_timestamp
939|generate_series|1184 1184 1186|1184|f|s|t|t|generate_series_timestamptz
940|mod|21 21|21|f|i|t|f|int2mod
941|mod|23 23|23|f|i|t|f|int4mod
944|char|25|18|f|i|t|f|text_char
947|mod|20 20|20|f|i|t|f|int8mod
1026|timezone|1186 1184|1114|f|i|t|f|timestamptz_izone
1065|pg_prepared_xact||2249|f|v|t|t|pg_prepared_xact
1066|generate_series|23 23 23|23|f|i|t|t|generate_series_step_int4
1067|generate_series|23 23|23|f|i|t|t|generate_series_int4
1068|generate_series|20 20 20|20|f|i|t|t|generate_series_step_int8
1069|generate_series|20 20|20|f|i|t|t|generate_series_int8
1081|format_type|26 23|25|f|s|f|f|format_type
1158|to_timestamp|701|1184|f|i|t|f|float8_timestamptz
1159|timezone|25 1184|1114|f|i|t|f|timestamptz_zone
1171|date_part|25 1184|701|f|s|t|f|timestamptz_part
1172|date_part|25 1186|701|f|i|t|f|interval_part
1175|justify_hours|1186|1186|f|i|t|f|interval_justify_hours
1181|age|28|23|f|s|t|f|xid_age
1194|log10|701|701|f|i|t|f|dlog10
1199|age|1184 1184|1186|f|i|t|f|timestamptz_age
1215|obj_description|26 19|25|f|s|t|f|
1216|col_description|26 23|25|f|s|t|f|
1217|date_trunc|25 1184|1184|f|s|t|f|timestamptz_trunc
1218|date_trunc|25 1186|1186|f|i|t|f|interval_trunc
1273|date_part|25 1266|701|f|i|t|f|timetz_part
1284|date_trunc|25 1184 25|1184|f|i|t|f|timestamptz_trunc_zone
1293|unnest|4537|3831|f|i|t|t|multirange_unnest
1295|justify_days|1186|1186|f|i|t|f|interval_justify_days
1299|now||1184|f|s|t|f|now
1317|length|25|23|f|i|t|f|textlen
1318|length|1042|23|f|i|t|f|bpcharlen
1340|log|701|701|f|i|t|f|dlog10
1341|ln|701|701|f|i|t|f|dlog1
1342|round|701|701|f|i|t|f|dround
1343|trunc|701|701|f|i|t|f|dtrunc
1344|sqrt|701|701|f|i|t|f|dsqrt
1347|exp|701|701|f|i|t|f|dexp
1348|obj_description|26|25|f|s|t|f|
1368|power|701 701|701|f|i|t|f|dpow
1373|isfinite|1082|16|f|i|t|f|date_finite
1376|factorial|20|1700|f|i|t|f|numeric_fac
1384|date_part|25 1082|701|f|i|t|f|
1385|date_part|25 1083|701|f|i|t|f|time_part
1386|age|1184|1186|f|s|t|f|
1387|pg_get_constraintdef|26|25|f|s|t|f|pg_get_constraintdef
1389|isfinite|1184|16|f|i|t|f|timestamp_finite
1390|isfinite|1186|16|f|i|t|f|interval_finite
1394|abs|700|700|f|i|t|f|float4abs
1395|abs|701|701|f|i|t|f|float8abs
1396|abs|20|20|f|i|t|f|int8abs
1397|abs|23|23|f|i|t|f|int4abs
1398|abs|21|21|f|i|t|f|int2abs
1401|varchar|19|1043|f|i|t|f|name_text
1402|current_schema||19|f|s|t|f|current_schema
1403|current_schemas|16|1003|f|s|t|f|current_schemas
1481|log10|1700|1700|f|i|t|f|
1530|length|601|701|f|i|t|f|lseg_length
1531|length|602|701|f|i|t|f|path_length
1574|nextval|2205|20|f|v|t|f|nextval_oid
1576|setval|2205 20|20|f|v|t|f|setval_oid
1597|pg_encoding_to_char|23|19|f|s|t|f|PG_encoding_to_char
1622|repeat|25 23|25|f|i|t|f|repeat
1637|like_escape|25 25|25|f|i|t|f|like_escape
1642|pg_get_userbyid|26|19|f|s|t|f|pg_get_userbyid
1643|pg_get_indexdef|26|25|f|s|t|f|pg_get_indexdef
1680|substring|1560 23 23|1560|f|i|t|f|bitsubstr
1681|length|1560|23|f|i|t|f|bitlength
1698|position|1560 1560|23|f|i|t|f|bitposition
1699|substring|1560 23|1560|f|i|t|f|bitsubstr_no_len
1705|abs|1700|1700|f|i|t|f|numeric_abs
1706|sign|1700|1700|f|i|t|f|numeric_sign
1707|round|1700 23|1700|f|i|t|f|numeric_round
1708|round|1700|1700|f|i|t|f|
1709|trunc|1700 23|1700|f|i|t|f|numeric_trunc
1710|trunc|1700|1700|f|i|t|f|
1711|ceil|1700|1700|f|i|t|f|numeric_ceil
1712|floor|1700|1700|f|i|t|f|numeric_floor
1713|length|17 19|23|f|s|t|f|length_in_encoding
1716|pg_get_expr|194 26|25|f|s|t|f|pg_get_expr
1728|mod|1700 1700|1700|f|i|t|f|numeric_mod
1730|sqrt|1700|1700|f|i|t|f|numeric_sqrt
1732|exp|1700|1700|f|i|t|f|numeric_exp
1734|ln|1700|1700|f|i|t|f|numeric_ln
1736|log|1700 1700|1700|f|i|t|f|numeric_log
1741|log|1700|1700|f|i|t|f|
1765|setval|2205 20 16|20|f|v|t|f|setval3_oid
1768|to_char|1186 25|25|f|s|t|f|interval_to_char
1770|to_char|1184 25|25|f|s|t|f|timestamptz_to_char
1772|to_char|1700 25|25|f|s|t|f|numeric_to_char
1773|to_char|23 25|25|f|s|t|f|int4_to_char
1774|to_char|20 25|25|f|s|t|f|int8_to_char
1775|to_char|700 25|25|f|s|t|f|float4_to_char
1776|to_char|701 25|25|f|s|t|f|float8_to_char
1778|to_timestamp|25 25|1184|f|s|t|f|to_timestamp
1780|to_date|25 25|1082|f|s|t|f|to_date
1922|has_table_privilege|19 25 25|16|f|s|t|f|has_table_privilege_name_name
1923|has_table_privilege|19 26 25|16|f|s|t|f|has_table_privilege_name_id
1924|has_table_privilege|26 25 25|16|f|s|t|f|has_table_privilege_id_name
1925|has_table_privilege|26 26 25|16|f|s|t|f|has_table_privilege_id_id
1926|has_table_privilege|25 25|16|f|s|t|f|has_table_privilege_name
1927|has_table_privilege|26 25|16|f|s|t|f|has_table_privilege_id
1973|div|1700 1700|1700|f|i|t|f|numeric_div_trunc
1993|shobj_description|26 19|25|f|s|t|f|
2009|like_escape|17 17|17|f|i|t|f|like_escape_bytea
2010|length|17|23|f|i|t|f|byteaoctetlen
2012|substring|17 23 23|17|f|i|t|f|bytea_substr
2013|substring|17 23|17|f|i|t|f|bytea_substr_no_len
2014|position|17 17|23|f|i|t|f|byteapos
2015|btrim|17 17|17|f|i|t|f|byteatrim
2020|date_trunc|25 1114|1114|f|i|t|f|timestamp_trunc
2021|date_part|25 1114|701|f|i|t|f|timestamp_part
2171|pg_cancel_backend|23|16|f|v|t|f|pg_cancel_backend
2880|pg_advisory_lock|20|2278|f|v|t|f|pg_advisory_lock_int8
2881|pg_advisory_lock_shared|20|2278|f|v|t|f|pg_advisory_lock_shared_int8
2882|pg_try_advisory_lock|20|16|f|v|t|f|pg_try_advisory_lock_int8
2883|pg_try_advisory_lock_shared|20|16|f|v|t|f|pg_try_advisory_lock_shared_int8
2884|pg_advisory_unlock|20|16|f|v|t|f|pg_advisory_unlock_int8
2885|pg_advisory_unlock_shared|20|16|f|v|t|f|pg_advisory_unlock_shared_int8
2886|pg_advisory_lock|23 23|2278|f|v|t|f|pg_advisory_lock_int4
2887|pg_advisory_lock_shared|23 23|2278|f|v|t|f|pg_advisory_lock_shared_int4
2888|pg_try_advisory_lock|23 23|16|f|v|t|f|pg_try_advisory_lock_int4
2889|pg_try_advisory_lock_shared|23 23|16|f|v|t|f|pg_try_advisory_lock_shared_int4
2890|pg_advisory_unlock|23 23|16|f|v|t|f|pg_advisory_unlock_int4
2891|pg_advisory_unlock_shared|23 23|16|f|v|t|f|pg_advisory_unlock_shared_int4
2892|pg_advisory_unlock_all||2278|f|v|t|f|pg_advisory_unlock_all
3035|pg_listening_channels||25|f|s|t|t|pg_listening_channels
3036|pg_notify|25 25|2278|f|v|f|f|pg_notify
3089|pg_advisory_xact_lock|20|2278|f|v|t|f|pg_advisory_xact_lock_int8
3090|pg_advisory_xact_lock_shared|20|2278|f|v|t|f|pg_advisory_xact_lock_shared_int8
3091|pg_try_advisory_xact_lock|20|16|f|v|t|f|pg_try_advisory_xact_lock_int8
3092|pg_try_advisory_xact_lock_shared|20|16|f|v|t|f|pg_try_advisory_xact_lock_shared_int8
3093|pg_advisory_xact_lock|23 23|2278|f|v|t|f|pg_advisory_xact_lock_int4
3094|pg_advisory_xact_lock_shared|23 23|2278|f|v|t|f|pg_advisory_xact_lock_shared_int4
3095|pg_try_advisory_xact_lock|23 23|16|f|v|t|f|pg_try_advisory_xact_lock_int4
3096|pg_try_advisory_xact_lock_shared|23 23|16|f|v|t|f|pg_try_advisory_xact_lock_shared_int4
3296|pg_notification_queue_usage||701|f|v|t|f|pg_notification_queue_usage
2096|pg_terminate_backend|23 20|16|f|v|t|f|pg_terminate_backend
2621|pg_reload_conf||16|f|v|t|f|pg_reload_conf
2848|pg_switch_wal||3220|f|v|t|f|pg_switch_wal
3098|pg_create_restore_point|25|3220|f|v|t|f|pg_create_restore_point
2026|pg_backend_pid||23|f|s|t|f|pg_backend_pid
3163|pg_trigger_depth||23|f|s|t|f|pg_trigger_depth
2037|timezone|25 1266|1266|f|s|t|f|timetz_zone
2038|timezone|1186 1266|1266|f|i|t|f|timetz_izone
2048|isfinite|1114|16|f|i|t|f|timestamp_finite
2049|to_char|1114 25|25|f|s|t|f|timestamp_to_char
2050|max|2277|2277|a|i|f|f|aggregate_dummy
2051|min|2277|2277|a|i|f|f|aggregate_dummy
2058|age|1114 1114|1186|f|i|t|f|timestamp_age
2059|age|1114|1186|f|s|t|f|
2069|timezone|25 1114|1184|f|i|t|f|timestamp_zone
2070|timezone|1186 1114|1184|f|i|t|f|timestamp_izone
2073|substring|25 25|25|f|i|t|f|textregexsubstr
2074|substring|25 25 25|25|f|i|t|f|
2077|current_setting|25|25|f|s|t|f|show_config_by_name
2078|set_config|25 25 16|25|f|v|f|f|set_config_by_name
2079|pg_table_is_visible|26|16|f|s|t|f|pg_table_is_visible
2080|pg_type_is_visible|26|16|f|s|t|f|pg_type_is_visible
2081|pg_function_is_visible|26|16|f|s|t|f|pg_function_is_visible
3842|pg_relation_is_updatable|2205 16|23|f|s|t|f|pg_relation_is_updatable
3843|pg_column_is_updatable|2205 21 16|16|f|s|t|f|pg_column_is_updatable
2085|substr|17 23 23|17|f|i|t|f|bytea_substr
2086|substr|17 23|17|f|i|t|f|bytea_substr_no_len
2087|replace|25 25 25|25|f|i|t|f|replace_text
2088|split_part|25 25 23|25|f|i|t|f|split_part
2100|avg|20|1700|a|i|f|f|aggregate_dummy
2101|avg|23|1700|a|i|f|f|aggregate_dummy
2102|avg|21|1700|a|i|f|f|aggregate_dummy
2103|avg|1700|1700|a|i|f|f|aggregate_dummy
2104|avg|700|701|a|i|f|f|aggregate_dummy
2105|avg|701|701|a|i|f|f|aggregate_dummy
2106|avg|1186|1186|a|i|f|f|aggregate_dummy
2107|sum|20|1700|a|i|f|f|aggregate_dummy
2108|sum|23|20|a|i|f|f|aggregate_dummy
2109|sum|21|20|a|i|f|f|aggregate_dummy
2110|sum|700|700|a|i|f|f|aggregate_dummy
2111|sum|701|701|a|i|f|f|aggregate_dummy
2112|sum|790|790|a|i|f|f|aggregate_dummy
2113|sum|1186|1186|a|i|f|f|aggregate_dummy
2114|sum|1700|1700|a|i|f|f|aggregate_dummy
2115|max|20|20|a|i|f|f|aggregate_dummy
2116|max|23|23|a|i|f|f|aggregate_dummy
2117|max|21|21|a|i|f|f|aggregate_dummy
2118|max|26|26|a|i|f|f|aggregate_dummy
2119|max|700|700|a|i|f|f|aggregate_dummy
2120|max|701|701|a|i|f|f|aggregate_dummy
2122|max|1082|1082|a|i|f|f|aggregate_dummy
2123|max|1083|1083|a|i|f|f|aggregate_dummy
2124|max|1266|1266|a|i|f|f|aggregate_dummy
2125|max|790|790|a|i|f|f|aggregate_dummy
2126|max|1114|1114|a|i|f|f|aggregate_dummy
2127|max|1184|1184|a|i|f|f|aggregate_dummy
2128|max|1186|1186|a|i|f|f|aggregate_dummy
2129|max|25|25|a|i|f|f|aggregate_dummy
2130|max|1700|1700|a|i|f|f|aggregate_dummy
2131|min|20|20|a|i|f|f|aggregate_dummy
2132|min|23|23|a|i|f|f|aggregate_dummy
2133|min|21|21|a|i|f|f|aggregate_dummy
2134|min|26|26|a|i|f|f|aggregate_dummy
2135|min|700|700|a|i|f|f|aggregate_dummy
2136|min|701|701|a|i|f|f|aggregate_dummy
2138|min|1082|1082|a|i|f|f|aggregate_dummy
2139|min|1083|1083|a|i|f|f|aggregate_dummy
2140|min|1266|1266|a|i|f|f|aggregate_dummy
2141|min|790|790|a|i|f|f|aggregate_dummy
2142|min|1114|1114|a|i|f|f|aggregate_dummy
2143|min|1184|1184|a|i|f|f|aggregate_dummy
2144|min|1186|1186|a|i|f|f|aggregate_dummy
2145|min|25|25|a|i|f|f|aggregate_dummy
2146|min|1700|1700|a|i|f|f|aggregate_dummy
2147|count|2276|20|a|i|f|f|aggregate_dummy
2148|variance|20|1700|a|i|f|f|aggregate_dummy
2149|variance|23|1700|a|i|f|f|aggregate_dummy
2150|variance|21|1700|a|i|f|f|aggregate_dummy
2151|variance|700|701|a|i|f|f|aggregate_dummy
2152|variance|701|701|a|i|f|f|aggregate_dummy
2153|variance|1700|1700|a|i|f|f|aggregate_dummy
2154|stddev|20|1700|a|i|f|f|aggregate_dummy
2155|stddev|23|1700|a|i|f|f|aggregate_dummy
2156|stddev|21|1700|a|i|f|f|aggregate_dummy
2157|stddev|700|701|a|i|f|f|aggregate_dummy
2158|stddev|701|701|a|i|f|f|aggregate_dummy
2159|stddev|1700|1700|a|i|f|f|aggregate_dummy
2167|ceiling|1700|1700|f|i|t|f|numeric_ceil
2169|power|1700 1700|1700|f|i|t|f|numeric_power
2170|width_bucket|1700 1700 1700 23|23|f|i|t|f|width_bucket_numeric
2199|inet_server_port||23|f|s|f|f|inet_server_port
2244|max|1042|1042|a|i|f|f|aggregate_dummy
2245|min|1042|1042|a|i|f|f|aggregate_dummy
2250|has_database_privilege|19 25 25|16|f|s|t|f|has_database_privilege_name_name
2251|has_database_privilege|19 26 25|16|f|s|t|f|has_database_privilege_name_id
2252|has_database_privilege|26 25 25|16|f|s|t|f|has_database_privilege_id_name
2253|has_database_privilege|26 26 25|16|f|s|t|f|has_database_privilege_id_id
2254|has_database_privilege|25 25|16|f|s|t|f|has_database_privilege_name
2255|has_database_privilege|26 25|16|f|s|t|f|has_database_privilege_id
2268|has_schema_privilege|19 25 25|16|f|s|t|f|has_schema_privilege_name_name
2269|has_schema_privilege|19 26 25|16|f|s|t|f|has_schema_privilege_name_id
2270|has_schema_privilege|26 25 25|16|f|s|t|f|has_schema_privilege_id_name
2271|has_schema_privilege|26 26 25|16|f|s|t|f|has_schema_privilege_id_id
2272|has_schema_privilege|25 25|16|f|s|t|f|has_schema_privilege_name
2273|has_schema_privilege|26 25|16|f|s|t|f|has_schema_privilege_id
2284|regexp_replace|25 25 25|25|f|i|t|f|textregexreplace_noopt
2285|regexp_replace|25 25 25 25|25|f|i|t|f|textregexreplace
2286|pg_total_relation_size|2205|20|f|v|t|f|pg_total_relation_size
2288|pg_size_pretty|20|25|f|i|t|f|pg_size_pretty
2308|ceil|701|701|f|i|t|f|dceil
2309|floor|701|701|f|i|t|f|dfloor
2310|sign|701|701|f|i|t|f|dsign
2311|md5|25|25|f|i|t|f|md5_text
2320|ceiling|701|701|f|i|t|f|dceil
2321|md5|17|25|f|i|t|f|md5_bytea
2325|pg_relation_size|2205|20|f|v|t|f|
2331|unnest|2277|2283|f|i|t|t|array_unnest
2332|pg_relation_size|2205 25|20|f|v|t|f|pg_relation_size
2507|pg_get_indexdef|26 23 16|25|f|s|t|f|pg_get_indexdef_ext
2508|pg_get_constraintdef|26 16|25|f|s|t|f|pg_get_constraintdef_ext
2509|pg_get_expr|194 26 16|25|f|s|t|f|pg_get_expr_ext
2517|bool_and|16|16|a|i|f|f|aggregate_dummy
2518|bool_or|16|16|a|i|f|f|aggregate_dummy
2560|pg_postmaster_start_time||1184|f|s|t|f|pg_postmaster_start_time
2034|pg_conf_load_time||1184|f|s|t|f|pg_conf_load_time
2641|var_samp|20|1700|a|i|f|f|aggregate_dummy
2642|var_samp|23|1700|a|i|f|f|aggregate_dummy
2643|var_samp|21|1700|a|i|f|f|aggregate_dummy
2644|var_samp|700|701|a|i|f|f|aggregate_dummy
2645|var_samp|701|701|a|i|f|f|aggregate_dummy
2646|var_samp|1700|1700|a|i|f|f|aggregate_dummy
2647|transaction_timestamp||1184|f|s|t|f|now
2648|statement_timestamp||1184|f|s|t|f|statement_timestamp
2649|clock_timestamp||1184|f|v|t|f|clock_timestamp
2711|justify_interval|1186|1186|f|i|t|f|interval_justify_interval
2712|stddev_samp|20|1700|a|i|f|f|aggregate_dummy
2713|stddev_samp|23|1700|a|i|f|f|aggregate_dummy
2714|stddev_samp|21|1700|a|i|f|f|aggregate_dummy
2715|stddev_samp|700|701|a|i|f|f|aggregate_dummy
2716|stddev_samp|701|701|a|i|f|f|aggregate_dummy
2717|stddev_samp|1700|1700|a|i|f|f|aggregate_dummy
2718|var_pop|20|1700|a|i|f|f|aggregate_dummy
2719|var_pop|23|1700|a|i|f|f|aggregate_dummy
2720|var_pop|21|1700|a|i|f|f|aggregate_dummy
2721|var_pop|700|701|a|i|f|f|aggregate_dummy
2722|var_pop|701|701|a|i|f|f|aggregate_dummy
2723|var_pop|1700|1700|a|i|f|f|aggregate_dummy
2724|stddev_pop|20|1700|a|i|f|f|aggregate_dummy
2725|stddev_pop|23|1700|a|i|f|f|aggregate_dummy
2726|stddev_pop|21|1700|a|i|f|f|aggregate_dummy
2727|stddev_pop|700|701|a|i|f|f|aggregate_dummy
2728|stddev_pop|701|701|a|i|f|f|aggregate_dummy
2729|stddev_pop|1700|1700|a|i|f|f|aggregate_dummy
2763|regexp_matches|25 25|1009|f|i|t|t|regexp_matches_no_flags
2764|regexp_matches|25 25 25|1009|f|i|t|t|regexp_matches
2765|regexp_split_to_table|25 25|25|f|i|t|t|regexp_split_to_table_no_flags
2766|regexp_split_to_table|25 25 25|25|f|i|t|t|regexp_split_to_table
2767|regexp_split_to_array|25 25|1009|f|i|t|f|regexp_split_to_array_no_flags
2768|regexp_split_to_array|25 25 25|1009|f|i|t|f|regexp_split_to_array
2797|max|27|27|a|i|f|f|aggregate_dummy
2798|min|27|27|a|i|f|f|aggregate_dummy
2803|count||20|a|i|f|f|aggregate_dummy
2849|pg_current_wal_lsn||3220|f|v|t|f|pg_current_wal_lsn
2997|pg_table_size|2205|20|f|v|t|f|pg_table_size
2998|pg_indexes_size|2205|20|f|v|t|f|pg_indexes_size
3058|concat|2276|25|f|s|f|f|text_concat
3059|concat_ws|25 2276|25|f|s|f|f|text_concat_ws
3060|left|25 23|25|f|i|t|f|text_left
3061|right|25 23|25|f|i|t|f|text_right
3062|reverse|25|25|f|i|t|f|text_reverse
3166|pg_size_pretty|1700|25|f|i|t|f|pg_size_pretty_numeric
3175|json_agg|2283|114|a|s|f|f|aggregate_dummy
3153|array_to_json|2277|114|f|s|t|f|array_to_json
3154|array_to_json|2277 16|114|f|s|t|f|array_to_json_pretty
3155|row_to_json|2249|114|f|s|t|f|row_to_json
3156|row_to_json|2249 16|114|f|s|t|f|row_to_json_pretty
3176|to_json|2283|114|f|s|t|f|to_json
3197|json_object_agg|2276 2276|114|a|s|f|f|aggregate_dummy
3198|json_build_array|2276|114|f|s|f|f|json_build_array
3199|json_build_array||114|f|s|f|f|json_build_array_noargs
3200|json_build_object|2276|114|f|s|f|f|json_build_object
3201|json_build_object||114|f|s|f|f|json_build_object_noargs
3202|json_object|1009|114|f|i|t|f|json_object
3203|json_object|1009 1009|114|f|i|t|f|json_object_two_arg
3207|jsonb_array_length|3802|23|f|i|t|f|jsonb_array_length
3208|jsonb_each|3802|2249|f|i|t|t|jsonb_each
3210|jsonb_typeof|3802|25|f|i|t|f|jsonb_typeof
3218|width_bucket|5077 5078|23|f|i|t|f|width_bucket_array
3219|jsonb_array_elements|3802|3802|f|i|t|t|jsonb_array_elements
3259|generate_series|1700 1700 1700|1700|f|i|t|t|generate_series_step_numeric
3260|generate_series|1700 1700|1700|f|i|t|t|generate_series_numeric
3262|jsonb_strip_nulls|3802|3802|f|i|t|f|jsonb_strip_nulls
3263|jsonb_object|1009|3802|f|i|t|f|jsonb_object
3264|jsonb_object|1009 1009|3802|f|i|t|f|jsonb_object_two_arg
3267|jsonb_agg|2283|3802|a|s|f|f|aggregate_dummy
3270|jsonb_object_agg|2276 2276|3802|a|i|f|f|aggregate_dummy
3271|jsonb_build_array|2276|3802|f|s|f|f|jsonb_build_array
3272|jsonb_build_array||3802|f|s|f|f|jsonb_build_array_noargs
3273|jsonb_build_object|2276|3802|f|s|f|f|jsonb_build_object
3274|jsonb_build_object||3802|f|s|f|f|jsonb_build_object_noargs
3281|scale|1700|23|f|i|t|f|numeric_scale
3294|current_setting|25 16|25|f|s|t|f|show_config_by_name_missing_ok
3305|jsonb_set|3802 1009 3802 16|3802|f|i|t|f|jsonb_set
3306|jsonb_pretty|3802|25|f|i|t|f|jsonb_pretty
3322|unnest|3614|2249|f|i|t|t|tsvector_unnest
3396|regexp_match|25 25|1009|f|i|t|f|regexp_match_no_flags
3397|regexp_match|25 25 25|1009|f|i|t|f|regexp_match
3436|pg_promote|16 23|16|f|v|t|f|pg_promote
3461|make_timestamp|23 23 23 23 23 701|1114|f|i|t|f|make_timestamp
3462|make_timestamptz|23 23 23 23 23 701|1184|f|s|t|f|make_timestamptz
3463|make_timestamptz|23 23 23 23 23 701 25|1184|f|s|t|f|make_timestamptz_at_timezone
3464|make_interval|23 23 23 23 23 23 701|1186|f|i|t|f|make_interval
3465|jsonb_array_elements_text|3802|25|f|i|t|t|jsonb_array_elements_text
3493|to_regtype|25|2206|f|s|t|f|to_regtype
3495|to_regclass|25|2205|f|s|t|f|to_regclass
3526|max|3500|3500|a|i|f|f|aggregate_dummy
3527|min|3500|3500|a|i|f|f|aggregate_dummy
3538|string_agg|25 25|25|a|i|f|f|aggregate_dummy
3545|string_agg|17 17|17|a|i|f|f|aggregate_dummy
3564|max|869|869|a|i|f|f|aggregate_dummy
3565|min|869|869|a|i|f|f|aggregate_dummy
3579|jsonb_insert|3802 1009 3802 16|3802|f|i|t|f|jsonb_insert
3711|length|3614|23|f|i|t|f|tsvector_length
3779|pg_create_physical_replication_slot|19 16 16|2249|f|v|t|f|pg_create_physical_replication_slot
3780|pg_drop_replication_slot|19|2278|f|v|t|f|pg_drop_replication_slot
3787|to_jsonb|2283|3802|f|s|t|f|to_jsonb
3810|pg_is_in_recovery||16|f|v|t|f|pg_is_in_recovery
3820|pg_last_wal_receive_lsn||3220|f|v|t|f|pg_last_wal_receive_lsn
3821|pg_last_wal_replay_lsn||3220|f|v|t|f|pg_last_wal_replay_lsn
3830|pg_last_xact_replay_timestamp||1184|f|v|t|f|pg_last_xact_replay_timestamp
3846|make_date|23 23 23|1082|f|i|t|f|make_date
3847|make_time|23 23 701|1083|f|i|t|f|make_time
3848|lower|3831|2283|f|i|t|f|range_lower
3849|upper|3831|2283|f|i|t|f|range_upper
3931|jsonb_object_keys|3802|25|f|i|t|t|jsonb_object_keys
3932|jsonb_each_text|3802|2249|f|i|t|t|jsonb_each_text
3955|json_array_elements|114|114|f|i|t|t|json_array_elements
3956|json_array_length|114|23|f|i|t|f|json_array_length
3957|json_object_keys|114|25|f|i|t|t|json_object_keys
3958|json_each|114|2249|f|i|t|t|json_each
3959|json_each_text|114|2249|f|i|t|t|json_each_text
3968|json_typeof|114|25|f|i|t|f|json_typeof
3969|json_array_elements_text|114|25|f|i|t|t|json_array_elements_text
4005|jsonb_path_exists|3802 4072 3802 16|16|f|i|t|f|jsonb_path_exists
4006|jsonb_path_query|3802 4072 3802 16|3802|f|i|t|t|jsonb_path_query
4007|jsonb_path_query_array|3802 4072 3802 16|3802|f|i|t|f|jsonb_path_query_array
4008|jsonb_path_query_first|3802 4072 3802 16|3802|f|i|t|f|jsonb_path_query_first
4009|jsonb_path_match|3802 4072 3802 16|16|f|i|t|f|jsonb_path_match
4086|to_regnamespace|25|4089|f|s|t|f|to_regnamespace
4112|trunc|774|774|f|i|t|f|macaddr8_trunc
4189|max|3220|3220|a|i|f|f|aggregate_dummy
4190|min|3220|3220|a|i|f|f|aggregate_dummy
4235|lower|4537|2283|f|i|t|f|multirange_lower
4236|upper|4537|2283|f|i|t|f|multirange_upper
5042|min_scale|1700|23|f|i|t|f|numeric_min_scale
5043|trim_scale|1700|1700|f|i|t|f|numeric_trim_scale
5044|gcd|23 23|23|f|i|t|f|int4gcd
5045|gcd|20 20|20|f|i|t|f|int8gcd
5046|lcm|23 23|23|f|i|t|f|int4lcm
5047|lcm|20 20|20|f|i|t|f|int8lcm
5048|gcd|1700 1700|1700|f|i|t|f|numeric_gcd
5049|lcm|1700 1700|1700|f|i|t|f|numeric_lcm
5054|jsonb_set_lax|3802 1009 3802 16 25|3802|f|i|f|f|jsonb_set_lax
5099|max|5069|5069|a|i|f|f|aggregate_dummy
5100|min|5069|5069|a|i|f|f|aggregate_dummy
6177|date_bin|1186 1114 1114|1114|f|i|t|f|timestamp_bin
6178|date_bin|1186 1184 1184|1184|f|i|t|f|timestamptz_bin
6195|ltrim|17 17|17|f|i|t|f|bytealtrim
6196|rtrim|17 17|17|f|i|t|f|byteartrim
6199|extract|25 1082|1700|f|i|t|f|extract_date
6200|extract|25 1083|1700|f|i|t|f|extract_time
6201|extract|25 1266|1700|f|i|t|f|extract_timetz
6202|extract|25 1114|1700|f|i|t|f|extract_timestamp
6203|extract|25 1184|1700|f|s|t|f|extract_timestamptz
6204|extract|25 1186|1700|f|i|t|f|extract_interval
6251|regexp_replace|25 25 25 23 23 25|25|f|i|t|f|textregexreplace_extended
6252|regexp_replace|25 25 25 23 23|25|f|i|t|f|textregexreplace_extended_no_flags
6253|regexp_replace|25 25 25 23|25|f|i|t|f|textregexreplace_extended_no_n
6254|regexp_count|25 25|23|f|i|t|f|regexp_count_no_start
6255|regexp_count|25 25 23|23|f|i|t|f|regexp_count_no_flags
6256|regexp_count|25 25 23 25|23|f|i|t|f|regexp_count
6257|regexp_instr|25 25|23|f|i|t|f|regexp_instr_no_start
6258|regexp_instr|25 25 23|23|f|i|t|f|regexp_instr_no_n
6259|regexp_instr|25 25 23 23|23|f|i|t|f|regexp_instr_no_endoption
6260|regexp_instr|25 25 23 23 23|23|f|i|t|f|regexp_instr_no_flags
6261|regexp_instr|25 25 23 23 23 25|23|f|i|t|f|regexp_instr_no_subexpr
6262|regexp_instr|25 25 23 23 23 25 23|23|f|i|t|f|regexp_instr
6263|regexp_like|25 25|16|f|i|t|f|regexp_like_no_flags
6264|regexp_like|25 25 25|16|f|i|t|f|regexp_like
6265|regexp_substr|25 25|25|f|i|t|f|regexp_substr_no_start
6266|regexp_substr|25 25 23|25|f|i|t|f|regexp_substr_no_n
6267|regexp_substr|25 25 23 23|25|f|i|t|f|regexp_substr_no_flags
6268|regexp_substr|25 25 23 23 25|25|f|i|t|f|regexp_substr_no_subexpr
6269|regexp_substr|25 25 23 23 25 23|25|f|i|t|f|regexp_substr
6274|generate_series|1184 1184 1186 25|1184|f|i|t|t|generate_series_timestamptz_at_zone
6334|timezone|1184|1114|f|s|t|f|timestamptz_at_local
6335|timezone|1114|1184|f|s|t|f|timestamp_at_local
6336|timezone|1266|1266|f|s|t|f|timetz_at_local
141|int4mul|23 23|23|f|i|t|f|int4mul
176|int2pl|21 21|21|f|i|t|f|int2pl
177|int4pl|23 23|23|f|i|t|f|int4pl
180|int2mi|21 21|21|f|i|t|f|int2mi
181|int4mi|23 23|23|f|i|t|f|int4mi
204|float4pl|700 700|700|f|i|t|f|float4pl
208|float4_accum|1022 700|1022|f|i|t|f|float4_accum
209|float4larger|700 700|700|f|i|t|f|float4larger
211|float4smaller|700 700|700|f|i|t|f|float4smaller
216|float8mul|701 701|701|f|i|t|f|float8mul
218|float8pl|701 701|701|f|i|t|f|float8pl
219|float8mi|701 701|701|f|i|t|f|float8mi
222|float8_accum|1022 701|1022|f|i|t|f|float8_accum
223|float8larger|701 701|701|f|i|t|f|float8larger
224|float8smaller|701 701|701|f|i|t|f|float8smaller
276|float8_combine|1022 1022|1022|f|i|t|f|float8_combine
378|array_append|5078 5077|5078|f|i|f|f|array_append
379|array_prepend|5077 5078|5078|f|i|f|f|array_prepend
383|array_cat|5078 5078|5078|f|i|f|f|array_cat
458|text_larger|25 25|25|f|i|t|f|text_larger
459|text_smaller|25 25|25|f|i|t|f|text_smaller
463|int8pl|20 20|20|f|i|t|f|int8pl
464|int8mi|20 20|20|f|i|t|f|int8mi
465|int8mul|20 20|20|f|i|t|f|int8mul
515|array_larger|2277 2277|2277|f|i|t|f|array_larger
516|array_smaller|2277 2277|2277|f|i|t|f|array_smaller
768|int4larger|23 23|23|f|i|t|f|int4larger
769|int4smaller|23 23|23|f|i|t|f|int4smaller
770|int2larger|21 21|21|f|i|t|f|int2larger
771|int2smaller|21 21|21|f|i|t|f|int2smaller
1138|date_larger|1082 1082|1082|f|i|t|f|date_larger
1139|date_smaller|1082 1082|1082|f|i|t|f|date_smaller
1169|interval_pl|1186 1186|1186|f|i|t|f|interval_pl
1195|timestamptz_smaller|1184 1184|1184|f|i|t|f|timestamp_smaller
1196|timestamptz_larger|1184 1184|1184|f|i|t|f|timestamp_larger
1197|interval_smaller|1186 1186|1186|f|i|t|f|interval_smaller
1198|interval_larger|1186 1186|1186|f|i|t|f|interval_larger
1219|int8inc|20|20|f|i|t|f|int8inc
1236|int8larger|20 20|20|f|i|t|f|int8larger
1237|int8smaller|20 20|20|f|i|t|f|int8smaller
1258|textcat|25 25|25|f|i|t|f|textcat
1724|numeric_add|1700 1700|1700|f|i|t|f|numeric_add
1725|numeric_sub|1700 1700|1700|f|i|t|f|numeric_sub
1726|numeric_mul|1700 1700|1700|f|i|t|f|numeric_mul
1766|numeric_smaller|1700 1700|1700|f|i|t|f|numeric_smaller
1767|numeric_larger|1700 1700|1700|f|i|t|f|numeric_larger
1830|float8_avg|1022|701|f|i|t|f|float8_avg
1831|float8_var_samp|1022|701|f|i|t|f|float8_var_samp
1832|float8_stddev_samp|1022|701|f|i|t|f|float8_stddev_samp
1840|int2_sum|20 21|20|f|i|f|f|int2_sum
1841|int4_sum|20 23|20|f|i|f|f|int4_sum
1898|int4and|23 23|23|f|i|t|f|int4and
1899|int4or|23 23|23|f|i|t|f|int4or
1900|int4xor|23 23|23|f|i|t|f|int4xor
1904|int8and|20 20|20|f|i|t|f|int8and
1905|int8or|20 20|20|f|i|t|f|int8or
1962|int2_avg_accum|1016 21|1016|f|i|t|f|int2_avg_accum
1963|int4_avg_accum|1016 23|1016|f|i|t|f|int4_avg_accum
1964|int8_avg|1016|1700|f|i|t|f|int8_avg
2011|byteacat|17 17|17|f|i|t|f|byteacat
2035|timestamp_smaller|1114 1114|1114|f|i|t|f|timestamp_smaller
2036|timestamp_larger|1114 1114|1114|f|i|t|f|timestamp_larger
2512|float8_var_pop|1022|701|f|i|t|f|float8_var_pop
2513|float8_stddev_pop|1022|701|f|i|t|f|float8_stddev_pop
2515|booland_statefunc|16 16|16|f|i|t|f|booland_statefunc
2516|boolor_statefunc|16 16|16|f|i|t|f|boolor_statefunc
2804|int8inc_any|20 2276|20|f|i|t|f|int8inc_any
3301|jsonb_concat|3802 3802|3802|f|i|t|f|jsonb_concat
3324|int4_avg_combine|1016 1016|1016|f|i|t|f|int4_avg_combine
3546|int8dec|20|20|f|i|t|f|int8dec
3547|int8dec_any|20 2276|20|f|i|t|f|int8dec_any
3570|int2_avg_accum_inv|1016 21|1016|f|i|t|f|int2_avg_accum_inv
3571|int4_avg_accum_inv|1016 23|1016|f|i|t|f|int4_avg_accum_inv
56|boollt|16 16|16|f|i|t|f|boollt
57|boolgt|16 16|16|f|i|t|f|boolgt
60|booleq|16 16|16|f|i|t|f|booleq
63|int2eq|21 21|16|f|i|t|f|int2eq
64|int2lt|21 21|16|f|i|t|f|int2lt
65|int4eq|23 23|16|f|i|t|f|int4eq
66|int4lt|23 23|16|f|i|t|f|int4lt
67|texteq|25 25|16|f|i|t|f|texteq
84|boolne|16 16|16|f|i|t|f|boolne
144|int4ne|23 23|16|f|i|t|f|int4ne
145|int2ne|21 21|16|f|i|t|f|int2ne
146|int2gt|21 21|16|f|i|t|f|int2gt
147|int4gt|23 23|16|f|i|t|f|int4gt
148|int2le|21 21|16|f|i|t|f|int2le
149|int4le|23 23|16|f|i|t|f|int4le
150|int4ge|23 23|16|f|i|t|f|int4ge
151|int2ge|21 21|16|f|i|t|f|int2ge
157|textne|25 25|16|f|i|t|f|textne
212|int4um|23|23|f|i|t|f|int4um
287|float4eq|700 700|16|f|i|t|f|float4eq
288|float4ne|700 700|16|f|i|t|f|float4ne
289|float4lt|700 700|16|f|i|t|f|float4lt
290|float4le|700 700|16|f|i|t|f|float4le
291|float4gt|700 700|16|f|i|t|f|float4gt
292|float4ge|700 700|16|f|i|t|f|float4ge
293|float8eq|701 701|16|f|i|t|f|float8eq
294|float8ne|701 701|16|f|i|t|f|float8ne
295|float8lt|701 701|16|f|i|t|f|float8lt
296|float8le|701 701|16|f|i|t|f|float8le
297|float8gt|701 701|16|f|i|t|f|float8gt
298|float8ge|701 701|16|f|i|t|f|float8ge
462|int8um|20|20|f|i|t|f|int8um
467|int8eq|20 20|16|f|i|t|f|int8eq
468|int8ne|20 20|16|f|i|t|f|int8ne
469|int8lt|20 20|16|f|i|t|f|int8lt
470|int8gt|20 20|16|f|i|t|f|int8gt
471|int8le|20 20|16|f|i|t|f|int8le
472|int8ge|20 20|16|f|i|t|f|int8ge
1086|date_eq|1082 1082|16|f|i|t|f|date_eq
1087|date_lt|1082 1082|16|f|i|t|f|date_lt
1088|date_le|1082 1082|16|f|i|t|f|date_le
1089|date_gt|1082 1082|16|f|i|t|f|date_gt
1090|date_ge|1082 1082|16|f|i|t|f|date_ge
1091|date_ne|1082 1082|16|f|i|t|f|date_ne
1152|timestamptz_eq|1184 1184|16|f|i|t|f|timestamp_eq
1153|timestamptz_ne|1184 1184|16|f|i|t|f|timestamp_ne
1154|timestamptz_lt|1184 1184|16|f|i|t|f|timestamp_lt
1155|timestamptz_le|1184 1184|16|f|i|t|f|timestamp_le
1156|timestamptz_ge|1184 1184|16|f|i|t|f|timestamp_ge
1157|timestamptz_gt|1184 1184|16|f|i|t|f|timestamp_gt
1162|interval_eq|1186 1186|16|f|i|t|f|interval_eq
1163|interval_ne|1186 1186|16|f|i|t|f|interval_ne
1164|interval_lt|1186 1186|16|f|i|t|f|interval_lt
1165|interval_le|1186 1186|16|f|i|t|f|interval_le
1166|interval_ge|1186 1186|16|f|i|t|f|interval_ge
1167|interval_gt|1186 1186|16|f|i|t|f|interval_gt
1691|boolle|16 16|16|f|i|t|f|boolle
1692|boolge|16 16|16|f|i|t|f|boolge
1718|numeric_eq|1700 1700|16|f|i|t|f|numeric_eq
1719|numeric_ne|1700 1700|16|f|i|t|f|numeric_ne
1720|numeric_gt|1700 1700|16|f|i|t|f|numeric_gt
1721|numeric_ge|1700 1700|16|f|i|t|f|numeric_ge
1722|numeric_lt|1700 1700|16|f|i|t|f|numeric_lt
1723|numeric_le|1700 1700|16|f|i|t|f|numeric_le
1771|numeric_uminus|1700|1700|f|i|t|f|numeric_uminus
2052|timestamp_eq|1114 1114|16|f|i|t|f|timestamp_eq
2053|timestamp_ne|1114 1114|16|f|i|t|f|timestamp_ne
2054|timestamp_lt|1114 1114|16|f|i|t|f|timestamp_lt
2055|timestamp_le|1114 1114|16|f|i|t|f|timestamp_le
2056|timestamp_ge|1114 1114|16|f|i|t|f|timestamp_ge
2057|timestamp_gt|1114 1114|16|f|i|t|f|timestamp_gt
2954|uuid_lt|2950 2950|16|f|i|t|f|uuid_lt
2955|uuid_le|2950 2950|16|f|i|t|f|uuid_le
2956|uuid_eq|2950 2950|16|f|i|t|f|uuid_eq
2957|uuid_ge|2950 2950|16|f|i|t|f|uuid_ge
2958|uuid_gt|2950 2950|16|f|i|t|f|uuid_gt
2959|uuid_ne|2950 2950|16|f|i|t|f|uuid_ne";

// Composite type OID | relation name | relation OID | array OID
pub const COMPOSITES: &str = "71|pg_type|1247|210
75|pg_attribute|1249|270
81|pg_proc|1255|272
83|pg_class|1259|273
1248|pg_database|1262|10052
2842|pg_authid|1260|10057
2843|pg_auth_members|1261|10058
6101|pg_subscription|6100|10112
10001|pg_attrdef|2604|10000
10003|pg_constraint|2606|10002
10005|pg_inherits|2611|10004
10007|pg_index|2610|10006
10009|pg_operator|2617|10008
10011|pg_opfamily|2753|10010
10013|pg_opclass|2616|10012
10015|pg_am|2601|10014
10017|pg_amop|2602|10016
10019|pg_amproc|2603|10018
10021|pg_language|2612|10020
10023|pg_largeobject_metadata|2995|10022
10027|pg_aggregate|2600|10026
10031|pg_statistic_ext|3381|10030
10035|pg_rewrite|2618|10034
10037|pg_trigger|2620|10036
10039|pg_event_trigger|3466|10038
10041|pg_description|2609|10040
10043|pg_cast|2605|10042
10045|pg_enum|3501|10044
10047|pg_namespace|2615|10046
10049|pg_conversion|2607|10048
10051|pg_depend|2608|10050
10056|pg_tablespace|1213|10055
10060|pg_shdepend|1214|10059
10062|pg_shdescription|2396|10061
10064|pg_ts_config|3602|10063
10068|pg_ts_dict|3600|10067
10070|pg_ts_parser|3601|10069
10072|pg_ts_template|3764|10071
10074|pg_extension|3079|10073
10076|pg_foreign_data_wrapper|2328|10075
10078|pg_foreign_server|1417|10077
10080|pg_user_mapping|1418|10079
10082|pg_foreign_table|3118|10081
10084|pg_policy|3256|10083
10088|pg_default_acl|826|10087
10090|pg_init_privs|3394|10089
10095|pg_collation|3456|10094
10099|pg_partitioned_table|3350|10098
10101|pg_range|3541|10100
10103|pg_transform|3576|10102
10105|pg_sequence|2224|10104
10107|pg_publication|6104|10106
10109|pg_publication_namespace|6237|10108
10111|pg_publication_rel|6106|10110
12002|pg_roles|12000|12001
12025|pg_rules|12023|12024
12030|pg_views|12028|12029
12035|pg_tables|12033|12034
12045|pg_indexes|12043|12044
12050|pg_sequences|12048|12049
12075|pg_locks|12073|12074
12092|pg_prepared_xacts|12090|12091
12097|pg_prepared_statements|12095|12096
12116|pg_hba_file_rules|12114|12115
12079|pg_cursors|12077|12078
12101|pg_seclabels|12099|12100
12124|pg_timezone_abbrevs|12122|12123
12128|pg_timezone_names|12126|12127
12106|pg_settings|12104|12105
12229|pg_stat_replication|12227|12228
12238|pg_stat_wal_receiver|12236|12237
12287|pg_stat_archiver|12285|12286
12268|pg_stat_database|12266|12267
12251|pg_stat_ssl|12249|12250
12224|pg_stat_activity|12222|12223";
