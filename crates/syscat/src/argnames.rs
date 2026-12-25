//! The parameter names and default counts of the built-in functions, as
//! PostgreSQL 17 lists them in `pg_proc`. Named notation reads them, and so
//! do the rows of `pg_proc`.

/// A line per function: `OID|name|argtypes|names|modes|defaults|allargtypes`.
/// Names are separated by commas and modes are one letter for each parameter.
pub const ARGUMENTS: &str = "1065|pg_prepared_xact||transaction,gid,prepared,ownerid,dbid|ooooo|0|28 25 1184 26 26
1136|pg_stat_get_wal||wal_records,wal_fpi,wal_bytes,wal_buffers_full,wal_write,wal_sync,wal_write_time,wal_sync_time,stats_reset|ooooooooo|0|20 20 1700 20 20 20 701 701 1184
1177|jsonb_path_exists_tz|3802 4072 3802 16|target,path,vars,silent||2|
1179|jsonb_path_query_tz|3802 4072 3802 16|target,path,vars,silent||2|
1180|jsonb_path_query_array_tz|3802 4072 3802 16|target,path,vars,silent||2|
1268|parse_ident|25 16|str,strict||1|
1371|pg_lock_status||locktype,database,relation,page,tuple,virtualxid,transactionid,classid,objid,objsubid,virtualtransaction,pid,mode,granted,fastpath,waitstart|oooooooooooooooo|0|25 26 26 23 21 25 28 26 26 21 25 23 25 16 16 1184
1686|pg_get_keywords||word,catcode,barelabel,catdesc,baredesc|ooooo|0|25 18 16 25 25
1689|aclexplode|1034|acl,grantor,grantee,privilege_type,is_grantable|ioooo|0|1034 26 26 25 16
2022|pg_stat_get_activity|23|pid,datid,pid,usesysid,application_name,state,query,wait_event_type,wait_event,xact_start,query_start,backend_start,state_change,client_addr,client_hostname,client_port,backend_xid,backend_xmin,backend_type,ssl,sslversion,sslcipher,sslbits,ssl_client_dn,ssl_client_serial,ssl_issuer_dn,gss_auth,gss_princ,gss_enc,gss_delegation,leader_pid,query_id|iooooooooooooooooooooooooooooooo|0|23 26 23 26 25 25 25 25 25 1184 1184 1184 1184 869 25 23 28 28 25 16 25 25 23 25 1700 25 16 25 16 16 23 20
2023|jsonb_path_query_first_tz|3802 4072 3802 16|target,path,vars,silent||2|
2030|jsonb_path_match_tz|3802 4072 3802 16|target,path,vars,silent||2|
2084|pg_show_all_settings||name,setting,unit,category,short_desc,extra_desc,context,vartype,source,min_val,max_val,enumvals,boot_val,reset_val,sourcefile,sourceline,pending_restart|ooooooooooooooooo|0|25 25 25 25 25 25 25 25 25 25 25 1009 25 25 25 23 16
2096|pg_terminate_backend|23 20|pid,timeout||1|
2172|pg_backup_start|25 16|label,fast||1|
2282|pg_get_backend_memory_contexts||name,ident,parent,level,total_bytes,total_nblocks,free_bytes,free_chunks,used_bytes|ooooooooo|0|25 25 25 23 20 20 20 20 20
2289|pg_options_to_table|1009|options_array,option_name,option_value|ioo|0|1009 25 25
2306|pg_stat_get_slru||name,blks_zeroed,blks_hit,blks_read,blks_written,blks_exists,flushes,truncates,stats_reset|ooooooooo|0|25 20 20 20 20 20 20 20 1184
2307|pg_stat_reset_slru|25|target||1|
2510|pg_prepared_statement||name,statement,prepare_time,parameter_types,result_types,from_sql,generic_plans,custom_plans|oooooooo|0|25 25 1184 2211 2211 16 20 20
2511|pg_cursor||name,statement,is_holdable,is_binary,is_scrollable,creation_time|oooooo|0|25 25 16 16 16 1184
2599|pg_timezone_abbrevs||abbrev,utc_offset,is_dst|ooo|0|25 1186 16
2623|pg_stat_file|25|filename,size,access,modification,change,creation,isdir|ioooooo|0|25 20 1184 1184 1184 1184 16
2739|pg_backup_stop|16|wait_for_archive,lsn,labelfile,spcmapfile|iooo|1|16 3220 25 25
2850|pg_walfile_name_offset|3220|lsn,file_name,file_offset|ioo|0|3220 25 23
2856|pg_timezone_names||name,abbrev,utc_offset,is_dst|oooo|0|25 25 1186 16
2923|table_to_xml|2205 16 16 25|tbl,nulls,tableforest,targetns||0|
2924|query_to_xml|25 16 16 25|query,nulls,tableforest,targetns||0|
2925|cursor_to_xml|1790 23 16 16 25|cursor,count,nulls,tableforest,targetns||0|
2926|table_to_xmlschema|2205 16 16 25|tbl,nulls,tableforest,targetns||0|
2927|query_to_xmlschema|25 16 16 25|query,nulls,tableforest,targetns||0|
2928|cursor_to_xmlschema|1790 16 16 25|cursor,nulls,tableforest,targetns||0|
2929|table_to_xml_and_xmlschema|2205 16 16 25|tbl,nulls,tableforest,targetns||0|
2930|query_to_xml_and_xmlschema|25 16 16 25|query,nulls,tableforest,targetns||0|
2933|schema_to_xml|19 16 16 25|schema,nulls,tableforest,targetns||0|
2934|schema_to_xmlschema|19 16 16 25|schema,nulls,tableforest,targetns||0|
2935|schema_to_xml_and_xmlschema|19 16 16 25|schema,nulls,tableforest,targetns||0|
2936|database_to_xml|16 16 25|nulls,tableforest,targetns||0|
2937|database_to_xmlschema|16 16 25|nulls,tableforest,targetns||0|
2938|database_to_xml_and_xmlschema|16 16 25|nulls,tableforest,targetns||0|
3078|pg_sequence_parameters|26|sequence_oid,start_value,minimum_value,maximum_value,increment,cycle_option,cache_size,data_type|iooooooo|0|26 20 20 20 20 16 20 26
3082|pg_available_extensions||name,default_version,comment|ooo|0|19 25 25
3083|pg_available_extension_versions||name,version,superuser,trusted,relocatable,schema,requires,comment|oooooooo|0|19 25 16 16 16 19 1003 25
3084|pg_extension_update_paths|19|name,source,target,path|iooo|0|19 25 25 25
3099|pg_stat_get_wal_senders||pid,state,sent_lsn,write_lsn,flush_lsn,replay_lsn,write_lag,flush_lag,replay_lag,sync_priority,sync_state,reply_time|oooooooooooo|0|23 25 3220 3220 3220 3220 1186 1186 1186 23 25 1184
3195|pg_stat_get_archiver||archived_count,last_archived_wal,last_archived_time,failed_count,last_failed_wal,last_failed_time,stats_reset|ooooooo|0|20 25 1184 20 25 1184 1184
3197|json_object_agg|2276 2276|key,value||0|
3208|jsonb_each|3802|from_json,key,value|ioo|0|3802 25 3802
3214|jsonb_object_field_text|3802 25|from_json,field_name||0|
3215|jsonb_array_element|3802 23|from_json,element_index||0|
3216|jsonb_array_element_text|3802 23|from_json,element_index||0|
3217|jsonb_extract_path|3802 1009|from_json,path_elems|iv|0|3802 1009
3219|jsonb_array_elements|3802|from_json,value|io|0|3802 3802
3270|jsonb_object_agg|2276 2276|key,value||0|
3305|jsonb_set|3802 1009 3802 16|jsonb_in,path,replacement,create_if_missing||1|
3307|pg_stat_file|25 16|filename,missing_ok,size,access,modification,change,creation,isdir|iioooooo|0|25 16 20 1184 1184 1184 1184 16
3317|pg_stat_get_wal_receiver||pid,status,receive_start_lsn,receive_start_tli,written_lsn,flushed_lsn,received_tli,last_msg_send_time,last_msg_receipt_time,latest_end_lsn,latest_end_time,slot_name,sender_host,sender_port,conninfo|ooooooooooooooo|0|23 25 3220 23 3220 3220 23 1184 1184 3220 1184 25 25 23 25
3318|pg_stat_get_progress_info|25|cmdtype,pid,datid,relid,param1,param2,param3,param4,param5,param6,param7,param8,param9,param10,param11,param12,param13,param14,param15,param16,param17,param18,param19,param20|iooooooooooooooooooooooo|0|25 23 26 26 20 20 20 20 20 20 20 20 20 20 20 20 20 20 20 20 20 20 20 20
3322|unnest|3614|tsvector,lexeme,positions,weights|iooo|0|3614 25 1005 1009
3329|pg_show_all_file_settings||sourcefile,sourceline,seqno,name,setting,applied,error|ooooooo|0|25 23 23 25 25 16 25
3343|jsonb_delete|3802 1009|from_json,path_elems|iv|0|3802 1009
3353|pg_ls_logdir||name,size,modification|ooo|0|25 20 1184
3354|pg_ls_waldir||name,size,modification|ooo|0|25 20 1184
3382|pg_identify_object_as_address|26 26 23|classid,objid,objsubid,type,object_names,object_args|iiiooo|0|26 26 23 25 1009 1009
3400|pg_config||name,setting|oo|0|25 25
3401|pg_hba_file_rules||rule_number,file_name,line_number,type,database,user_name,address,netmask,auth_method,options,error|ooooooooooo|0|23 25 23 25 1009 1009 25 25 25 1009 25
3423|pg_partition_tree|2205|rootrelid,relid,parentrelid,isleaf,level|ioooo|0|2205 2205 2205 16 23
3425|pg_partition_ancestors|2205|partitionid,relid|io|0|2205 2205
3427|pg_mcv_list_items|5017|mcv_list,index,values,nulls,frequency,base_frequency|iooooo|0|5017 23 1009 1000 701 701
3436|pg_promote|16 23|wait,wait_seconds||2|
3441|pg_control_system||pg_control_version,catalog_version_no,system_identifier,pg_control_last_modified|oooo|0|23 23 20 1184
3442|pg_control_checkpoint||checkpoint_lsn,redo_lsn,redo_wal_file,timeline_id,prev_timeline_id,full_page_writes,next_xid,next_oid,next_multixact_id,next_multi_offset,oldest_xid,oldest_xid_dbid,oldest_active_xid,oldest_multi_xid,oldest_multi_dbid,oldest_commit_ts_xid,newest_commit_ts_xid,checkpoint_time|oooooooooooooooooo|0|3220 3220 25 23 23 16 25 26 28 28 28 26 28 28 26 28 28 1184
3443|pg_control_recovery||min_recovery_end_lsn,min_recovery_end_timeline,backup_start_lsn,backup_end_lsn,end_of_backup_record_required|ooooo|0|3220 23 3220 3220 16
3444|pg_control_init||max_data_alignment,database_block_size,blocks_per_segment,wal_block_size,bytes_per_wal_segment,max_identifier_length,max_index_columns,max_toast_chunk_size,large_object_chunk_size,float8_pass_by_value,data_page_checksum_version|ooooooooooo|0|23 23 23 23 23 23 23 23 23 16 23
3461|make_timestamp|23 23 23 23 23 701|year,month,mday,hour,min,sec||0|
3462|make_timestamptz|23 23 23 23 23 701|year,month,mday,hour,min,sec||0|
3463|make_timestamptz|23 23 23 23 23 701 25|year,month,mday,hour,min,sec,timezone||0|
3464|make_interval|23 23 23 23 23 23 701|years,months,weeks,days,hours,mins,secs||7|
3465|jsonb_array_elements_text|3802|from_json,value|io|0|3802 25
3478|jsonb_object_field|3802 25|from_json,field_name||0|
3538|string_agg|25 25|value,delimiter||0|
3545|string_agg|17 17|value,delimiter||0|
3566|pg_event_trigger_dropped_objects||classid,objid,objsubid,original,normal,is_temporary,object_type,schema_name,object_name,object_identity,address_names,address_args|oooooooooooo|0|26 26 23 16 16 16 25 25 25 25 1009 1009
3577|pg_logical_emit_message|16 25 25 16|transactional,prefix,message,flush||1|
3578|pg_logical_emit_message|16 25 17 16|transactional,prefix,message,flush||1|
3579|jsonb_insert|3802 1009 3802 16|jsonb_in,path,replacement,insert_after||1|
3583|pg_last_committed_xact||xid,timestamp,roident|ooo|0|28 1184 26
3689|ts_stat|25|query,word,ndoc,nentry|iooo|0|25 25 23 23
3690|ts_stat|25 25|query,weights,word,ndoc,nentry|iiooo|0|25 25 25 23 23
3713|ts_token_type|26|parser_oid,tokid,alias,description|iooo|0|26 23 25 25
3714|ts_token_type|25|parser_name,tokid,alias,description|iooo|0|25 23 25 25
3715|ts_parse|26 25|parser_oid,txt,tokid,token|iioo|0|26 25 23 25
3716|ts_parse|25 25|parser_name,txt,tokid,token|iioo|0|25 25 23 25
3775|pg_stat_reset_shared|25|target||1|
3779|pg_create_physical_replication_slot|19 16 16|slot_name,immediately_reserve,temporary,slot_name,lsn|iiioo|2|19 16 16 19 3220
3781|pg_get_replication_slots||slot_name,plugin,slot_type,datoid,temporary,active,active_pid,xmin,catalog_xmin,restart_lsn,confirmed_flush_lsn,wal_status,safe_wal_size,two_phase,inactive_since,conflicting,invalidation_reason,failover,synced|ooooooooooooooooooo|0|19 19 25 26 16 16 23 28 28 3220 3220 25 20 16 1184 16 25 16 16
3782|pg_logical_slot_get_changes|19 3220 23 1009|slot_name,upto_lsn,upto_nchanges,options,lsn,xid,data|iiivooo|1|19 3220 23 1009 3220 28 25
3783|pg_logical_slot_get_binary_changes|19 3220 23 1009|slot_name,upto_lsn,upto_nchanges,options,lsn,xid,data|iiivooo|1|19 3220 23 1009 3220 28 17
3784|pg_logical_slot_peek_changes|19 3220 23 1009|slot_name,upto_lsn,upto_nchanges,options,lsn,xid,data|iiivooo|1|19 3220 23 1009 3220 28 25
3785|pg_logical_slot_peek_binary_changes|19 3220 23 1009|slot_name,upto_lsn,upto_nchanges,options,lsn,xid,data|iiivooo|1|19 3220 23 1009 3220 28 17
3786|pg_create_logical_replication_slot|19 19 16 16 16|slot_name,plugin,temporary,twophase,failover,slot_name,lsn|iiiiioo|3|19 19 16 16 16 19 3220
3819|pg_get_multixact_members|28|multixid,xid,mode|ioo|0|28 28 25
3839|pg_identify_object|26 26 23|classid,objid,objsubid,type,schema,name,identity|iiioooo|0|26 26 23 25 25 25 25
3846|make_date|23 23 23|year,month,day||0|
3847|make_time|23 23 701|hour,min,sec||0|
3878|pg_replication_slot_advance|19 3220|slot_name,upto_lsn,slot_name,end_lsn|iioo|0|19 3220 19 3220
3932|jsonb_each_text|3802|from_json,key,value|ioo|0|3802 25 25
3940|jsonb_extract_path_text|3802 1009|from_json,path_elems|iv|0|3802 1009
3947|json_object_field|114 25|from_json,field_name||0|
3948|json_object_field_text|114 25|from_json,field_name||0|
3949|json_array_element|114 23|from_json,element_index||0|
3950|json_array_element_text|114 23|from_json,element_index||0|
3951|json_extract_path|114 1009|from_json,path_elems|iv|0|114 1009
3953|json_extract_path_text|114 1009|from_json,path_elems|iv|0|114 1009
3954|pg_get_object_address|25 1009 1009|type,object_names,object_args,classid,objid,objsubid|iiiooo|0|25 1009 1009 26 26 23
3955|json_array_elements|114|from_json,value|io|0|114 114
3958|json_each|114|from_json,key,value|ioo|0|114 25 114
3959|json_each_text|114|from_json,key,value|ioo|0|114 25 25
3960|json_populate_record|2283 114 16|base,from_json,use_json_as_text||1|
3961|json_populate_recordset|2283 114 16|base,from_json,use_json_as_text||1|
3969|json_array_elements_text|114|from_json,value|io|0|114 25
4005|jsonb_path_exists|3802 4072 3802 16|target,path,vars,silent||2|
4006|jsonb_path_query|3802 4072 3802 16|target,path,vars,silent||2|
4007|jsonb_path_query_array|3802 4072 3802 16|target,path,vars,silent||2|
4008|jsonb_path_query_first|3802 4072 3802 16|target,path,vars,silent||2|
4009|jsonb_path_match|3802 4072 3802 16|target,path,vars,silent||2|
4220|pg_copy_physical_replication_slot|19 19 16|src_slot_name,dst_slot_name,temporary,slot_name,lsn|iiioo|0|19 19 16 19 3220
4221|pg_copy_physical_replication_slot|19 19|src_slot_name,dst_slot_name,slot_name,lsn|iioo|0|19 19 19 3220
4222|pg_copy_logical_replication_slot|19 19 16 19|src_slot_name,dst_slot_name,temporary,plugin,slot_name,lsn|iiiioo|0|19 19 16 19 19 3220
4223|pg_copy_logical_replication_slot|19 19 16|src_slot_name,dst_slot_name,temporary,slot_name,lsn|iiioo|0|19 19 16 19 3220
4224|pg_copy_logical_replication_slot|19 19|src_slot_name,dst_slot_name,slot_name,lsn|iioo|0|19 19 19 3220
4350|normalize|25 25|||1|
4351|is_normalized|25 25|||1|
4566|pg_event_trigger_table_rewrite_oid||oid|o|0|26
4568|pg_event_trigger_ddl_commands||classid,objid,objsubid,command_tag,object_type,schema_name,object_identity,in_extension,command|ooooooooo|0|26 26 23 25 25 25 25 16 32
5029|pg_ls_tmpdir||name,size,modification|ooo|0|25 20 1184
5030|pg_ls_tmpdir|26|tablespace,name,size,modification|iooo|0|26 25 20 1184
5031|pg_ls_archive_statusdir||name,size,modification|ooo|0|25 20 1184
5052|pg_get_shmem_allocations||name,off,size,allocated_size|oooo|0|25 20 20 20
5054|jsonb_set_lax|3802 1009 3802 16 25|jsonb_in,path,replacement,create_if_missing,null_value_treatment||2|
6014|pg_show_replication_origin_status||local_id,external_id,remote_lsn,local_lsn|oooo|0|26 25 3220 3220
6107|pg_stat_get_backend_subxact|23|bid,subxact_count,subxact_overflowed|ioo|0|23 23 16
6118|pg_stat_get_subscription|26|subid,subid,relid,pid,leader_pid,received_lsn,last_msg_send_time,last_msg_receipt_time,latest_end_lsn,latest_end_time,worker_type|ioooooooooo|0|26 26 26 23 23 3220 1184 1184 3220 1184 25
6119|pg_get_publication_tables|1009|pubname,pubid,relid,attrs,qual|voooo|0|1009 26 26 22 194
6159|pg_get_catalog_foreign_keys||fktable,fkcols,pktable,pkcols,is_array,is_opt|oooooo|0|2205 1009 2205 1009 16 16
6168|pg_xact_commit_timestamp_origin|28|xid,timestamp,roident|ioo|0|28 1184 26
6169|pg_stat_get_replication_slot|25|slot_name,slot_name,spill_txns,spill_count,spill_bytes,stream_txns,stream_count,stream_bytes,total_txns,total_bytes,stats_reset|ioooooooooo|0|25 25 20 20 20 20 20 20 20 20 1184
6183|ts_debug|3734 25|config,document,alias,description,token,dictionaries,dictionary,lexemes|iioooooo|0|3734 25 25 25 25 3770 3769 1009
6184|ts_debug|25|document,alias,description,token,dictionaries,dictionary,lexemes|ioooooo|0|25 25 25 25 3770 3769 1009
6211|pg_input_error_info|25 25|value,type_name,message,detail,hint,sql_error_code|iioooo|0|25 25 25 25 25 25
6212|random_normal|701 701|mean,stddev||2|
6213|pg_split_walfile_name|25|file_name,segment_number,timeline_id|ioo|0|25 1700 20
6214|pg_stat_get_io||backend_type,object,context,reads,read_time,writes,write_time,writebacks,writeback_time,extends,extend_time,op_bytes,hits,evictions,reuses,fsyncs,fsync_time,stats_reset|oooooooooooooooooo|0|25 25 25 20 701 20 701 20 701 20 701 20 20 20 20 20 701 1184
6224|pg_get_wal_resource_managers||rm_id,rm_name,rm_builtin|ooo|0|23 25 16
6231|pg_stat_get_subscription_stats|26|subid,subid,apply_error_count,sync_error_count,stats_reset|ioooo|0|26 26 20 20 1184
6248|pg_stat_get_recovery_prefetch||stats_reset,prefetch,hit,skip_init,skip_new,skip_fpw,skip_rep,wal_distance,block_distance,io_depth|oooooooooo|0|1184 20 20 20 20 20 20 23 23 23
6250|pg_ident_file_mappings||map_number,file_name,line_number,map_name,sys_name,pg_username,error|ooooooo|0|23 25 23 25 25 25 25
6270|pg_ls_logicalsnapdir||name,size,modification|ooo|0|25 20 1184
6271|pg_ls_logicalmapdir||name,size,modification|ooo|0|25 20 1184
6272|pg_ls_replslotdir|25|slot_name,name,size,modification|iooo|0|25 25 20 1184
6280|json_object_agg_strict|2276 2276|key,value||0|
6281|json_object_agg_unique|2276 2276|key,value||0|
6282|json_object_agg_unique_strict|2276 2276|key,value||0|
6288|jsonb_object_agg_strict|2276 2276|key,value||0|
6289|jsonb_object_agg_unique|2276 2276|key,value||0|
6290|jsonb_object_agg_unique_strict|2276 2276|key,value||0|
6318|pg_get_wait_events||type,name,description|ooo|0|25 25 25
6321|pg_available_wal_summaries||tli,start_lsn,end_lsn|ooo|0|20 3220 3220
6322|pg_wal_summary_contents|20 3220 3220|tli,start_lsn,end_lsn,relfilenode,reltablespace,reldatabase,relforknumber,relblocknumber,is_limit_block|iiioooooo|0|20 3220 3220 26 26 26 21 20 16
6323|pg_get_wal_summarizer_state||summarized_tli,summarized_lsn,pending_lsn,summarizer_pid|oooo|0|20 3220 3220 23
6339|random|23 23|min,max||0|
6340|random|20 20|min,max||0|
6341|random|1700 1700|min,max||0|";
