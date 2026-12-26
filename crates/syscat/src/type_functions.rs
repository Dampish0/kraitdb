//! The functions that read and write the built-in types, as `pg_type` names
//! them and `pg_proc` lists them.

/// In the layout of `metadata::PROCS`.
const FUNCTIONS_1: &str = "31|byteaout|17|2275|f|i|t|f|byteaout
33|charout|18|2275|f|i|t|f|charout
34|namein|2275|19|f|i|t|f|namein
35|nameout|19|2275|f|i|t|f|nameout
38|int2in|2275|21|f|i|t|f|int2in
39|int2out|21|2275|f|i|t|f|int2out
40|int2vectorin|2275|22|f|i|t|f|int2vectorin
41|int2vectorout|22|2275|f|i|t|f|int2vectorout
42|int4in|2275|23|f|i|t|f|int4in
43|int4out|23|2275|f|i|t|f|int4out
44|regprocin|2275|24|f|s|t|f|regprocin
45|regprocout|24|2275|f|s|t|f|regprocout
46|textin|2275|25|f|i|t|f|textin
47|textout|25|2275|f|i|t|f|textout
48|tidin|2275|27|f|i|t|f|tidin
49|tidout|27|2275|f|i|t|f|tidout
50|xidin|2275|28|f|i|t|f|xidin
51|xidout|28|2275|f|i|t|f|xidout
52|cidin|2275|29|f|i|t|f|cidin
53|cidout|29|2275|f|i|t|f|cidout
54|oidvectorin|2275|30|f|i|t|f|oidvectorin
55|oidvectorout|30|2275|f|i|t|f|oidvectorout
86|pg_ddl_command_in|2275|32|f|i|t|f|pg_ddl_command_in
87|pg_ddl_command_out|32|2275|f|i|t|f|pg_ddl_command_out
88|pg_ddl_command_recv|2281|32|f|i|t|f|pg_ddl_command_recv
90|pg_ddl_command_send|32|17|f|i|t|f|pg_ddl_command_send
109|unknownin|2275|705|f|i|t|f|unknownin
110|unknownout|705|2275|f|i|t|f|unknownout
117|point_in|2275|600|f|i|t|f|point_in
118|point_out|600|2275|f|i|t|f|point_out
119|lseg_in|2275|601|f|i|t|f|lseg_in
120|lseg_out|601|2275|f|i|t|f|lseg_out
121|path_in|2275|602|f|i|t|f|path_in
122|path_out|602|2275|f|i|t|f|path_out
123|box_in|2275|603|f|i|t|f|box_in
124|box_out|603|2275|f|i|t|f|box_out
195|pg_node_tree_in|2275|194|f|i|t|f|pg_node_tree_in
196|pg_node_tree_out|194|2275|f|i|t|f|pg_node_tree_out
197|pg_node_tree_recv|2281|194|f|s|t|f|pg_node_tree_recv
198|pg_node_tree_send|194|17|f|s|t|f|pg_node_tree_send
200|float4in|2275|700|f|i|t|f|float4in
201|float4out|700|2275|f|i|t|f|float4out
214|float8in|2275|701|f|i|t|f|float8in
215|float8out|701|2275|f|i|t|f|float8out
267|table_am_handler_in|2275|269|f|i|f|f|table_am_handler_in
268|table_am_handler_out|269|2275|f|i|t|f|table_am_handler_out
321|json_in|2275|114|f|i|t|f|json_in
322|json_out|114|2275|f|i|t|f|json_out
323|json_recv|2281|114|f|i|t|f|json_recv
324|json_send|114|17|f|i|t|f|json_send
326|index_am_handler_in|2275|325|f|i|f|f|index_am_handler_in
327|index_am_handler_out|325|2275|f|i|t|f|index_am_handler_out
347|poly_in|2275|604|f|i|t|f|poly_in
348|poly_out|604|2275|f|i|t|f|poly_out
436|macaddr_in|2275|829|f|i|t|f|macaddr_in
437|macaddr_out|829|2275|f|i|t|f|macaddr_out
460|int8in|2275|20|f|i|t|f|int8in
461|int8out|20|2275|f|i|t|f|int8out
750|array_in|2275 26 23|2277|f|s|t|f|array_in
751|array_out|2277|2275|f|s|t|f|array_out
886|cash_in|2275|790|f|s|t|f|cash_in
887|cash_out|790|2275|f|s|t|f|cash_out
910|inet_in|2275|869|f|i|t|f|inet_in
911|inet_out|869|2275|f|i|t|f|inet_out
1031|aclitemin|2275|1033|f|s|t|f|aclitemin
1032|aclitemout|1033|2275|f|s|t|f|aclitemout
1044|bpcharin|2275 26 23|1042|f|i|t|f|bpcharin
1045|bpcharout|1042|2275|f|i|t|f|bpcharout
1046|varcharin|2275 26 23|1043|f|i|t|f|varcharin
1047|varcharout|1043|2275|f|i|t|f|varcharout
1084|date_in|2275|1082|f|s|t|f|date_in
1085|date_out|1082|2275|f|s|t|f|date_out
1143|time_in|2275 26 23|1083|f|s|t|f|time_in
1144|time_out|1083|2275|f|i|t|f|time_out
1150|timestamptz_in|2275 26 23|1184|f|s|t|f|timestamptz_in
1151|timestamptz_out|1184|2275|f|s|t|f|timestamptz_out
1160|interval_in|2275 26 23|1186|f|s|t|f|interval_in
1161|interval_out|1186|2275|f|s|t|f|interval_out
1242|boolin|2275|16|f|i|t|f|boolin
1243|boolout|16|2275|f|i|t|f|boolout
1244|byteain|2275|17|f|i|t|f|byteain
1245|charin|2275|18|f|i|t|f|charin
1267|cidr_in|2275|650|f|i|t|f|cidr_in
1312|timestamp_in|2275 26 23|1114|f|s|t|f|timestamp_in
1313|timestamp_out|1114|2275|f|s|t|f|timestamp_out
1350|timetz_in|2275 26 23|1266|f|s|t|f|timetz_in
1351|timetz_out|1266|2275|f|i|t|f|timetz_out
1427|cidr_out|650|2275|f|i|t|f|cidr_out
1450|circle_in|2275|718|f|i|t|f|circle_in
1451|circle_out|718|2275|f|i|t|f|circle_out
1490|line_in|2275|628|f|i|t|f|line_in
1491|line_out|628|2275|f|i|t|f|line_out
1564|bit_in|2275 26 23|1560|f|i|t|f|bit_in
1565|bit_out|1560|2275|f|i|t|f|bit_out
1579|varbit_in|2275 26 23|1562|f|i|t|f|varbit_in
1580|varbit_out|1562|2275|f|i|t|f|varbit_out
1701|numeric_in|2275 26 23|1700|f|i|t|f|numeric_in
1702|numeric_out|1700|2275|f|i|t|f|numeric_out
1798|oidin|2275|26|f|i|t|f|oidin
1799|oidout|26|2275|f|i|t|f|oidout
2212|regprocedurein|2275|2202|f|s|t|f|regprocedurein
2213|regprocedureout|2202|2275|f|s|t|f|regprocedureout
2214|regoperin|2275|2203|f|s|t|f|regoperin
2215|regoperout|2203|2275|f|s|t|f|regoperout
2216|regoperatorin|2275|2204|f|s|t|f|regoperatorin
2217|regoperatorout|2204|2275|f|s|t|f|regoperatorout
2218|regclassin|2275|2205|f|s|t|f|regclassin
2219|regclassout|2205|2275|f|s|t|f|regclassout
2220|regtypein|2275|2206|f|s|t|f|regtypein
2221|regtypeout|2206|2275|f|s|t|f|regtypeout
2290|record_in|2275 26 23|2249|f|s|t|f|record_in
2291|record_out|2249|2275|f|s|t|f|record_out
2292|cstring_in|2275|2275|f|i|t|f|cstring_in
2293|cstring_out|2275|2275|f|i|t|f|cstring_out
2294|any_in|2275|2276|f|i|t|f|any_in
2295|any_out|2276|2275|f|i|t|f|any_out
2296|anyarray_in|2275|2277|f|i|t|f|anyarray_in
2297|anyarray_out|2277|2275|f|s|t|f|anyarray_out
2298|void_in|2275|2278|f|i|t|f|void_in
2299|void_out|2278|2275|f|i|t|f|void_out
2300|trigger_in|2275|2279|f|i|f|f|trigger_in
2301|trigger_out|2279|2275|f|i|t|f|trigger_out
2302|language_handler_in|2275|2280|f|i|f|f|language_handler_in
2303|language_handler_out|2280|2275|f|i|t|f|language_handler_out
2304|internal_in|2275|2281|f|i|f|f|internal_in
2305|internal_out|2281|2275|f|i|t|f|internal_out
2312|anyelement_in|2275|2283|f|i|t|f|anyelement_in
2313|anyelement_out|2283|2275|f|i|t|f|anyelement_out
2400|array_recv|2281 26 23|2277|f|s|t|f|array_recv
2401|array_send|2277|17|f|s|t|f|array_send
2402|record_recv|2281 26 23|2249|f|s|t|f|record_recv
2403|record_send|2249|17|f|s|t|f|record_send
2404|int2recv|2281|21|f|i|t|f|int2recv
2405|int2send|21|17|f|i|t|f|int2send
2406|int4recv|2281|23|f|i|t|f|int4recv
2407|int4send|23|17|f|i|t|f|int4send
2408|int8recv|2281|20|f|i|t|f|int8recv
2409|int8send|20|17|f|i|t|f|int8send
2410|int2vectorrecv|2281|22|f|i|t|f|int2vectorrecv
2411|int2vectorsend|22|17|f|i|t|f|int2vectorsend
2412|bytearecv|2281|17|f|i|t|f|bytearecv
2413|byteasend|17|17|f|i|t|f|byteasend
2414|textrecv|2281|25|f|s|t|f|textrecv
2415|textsend|25|17|f|s|t|f|textsend
2416|unknownrecv|2281|705|f|i|t|f|unknownrecv
2417|unknownsend|705|17|f|i|t|f|unknownsend
2418|oidrecv|2281|26|f|i|t|f|oidrecv
2419|oidsend|26|17|f|i|t|f|oidsend
2420|oidvectorrecv|2281|30|f|i|t|f|oidvectorrecv
2421|oidvectorsend|30|17|f|i|t|f|oidvectorsend
2422|namerecv|2281|19|f|s|t|f|namerecv
2423|namesend|19|17|f|s|t|f|namesend
2424|float4recv|2281|700|f|i|t|f|float4recv
2425|float4send|700|17|f|i|t|f|float4send
2426|float8recv|2281|701|f|i|t|f|float8recv
2427|float8send|701|17|f|i|t|f|float8send
2428|point_recv|2281|600|f|i|t|f|point_recv
2429|point_send|600|17|f|i|t|f|point_send
2430|bpcharrecv|2281 26 23|1042|f|s|t|f|bpcharrecv
2431|bpcharsend|1042|17|f|s|t|f|bpcharsend
2432|varcharrecv|2281 26 23|1043|f|s|t|f|varcharrecv
2433|varcharsend|1043|17|f|s|t|f|varcharsend
2434|charrecv|2281|18|f|i|t|f|charrecv
2435|charsend|18|17|f|i|t|f|charsend
2436|boolrecv|2281|16|f|i|t|f|boolrecv
2437|boolsend|16|17|f|i|t|f|boolsend
2438|tidrecv|2281|27|f|i|t|f|tidrecv
2439|tidsend|27|17|f|i|t|f|tidsend
2440|xidrecv|2281|28|f|i|t|f|xidrecv
2441|xidsend|28|17|f|i|t|f|xidsend
2442|cidrecv|2281|29|f|i|t|f|cidrecv
2443|cidsend|29|17|f|i|t|f|cidsend
2444|regprocrecv|2281|24|f|i|t|f|regprocrecv
2445|regprocsend|24|17|f|i|t|f|regprocsend
2446|regprocedurerecv|2281|2202|f|i|t|f|regprocedurerecv
2447|regproceduresend|2202|17|f|i|t|f|regproceduresend
2448|regoperrecv|2281|2203|f|i|t|f|regoperrecv
2449|regopersend|2203|17|f|i|t|f|regopersend
2450|regoperatorrecv|2281|2204|f|i|t|f|regoperatorrecv
2451|regoperatorsend|2204|17|f|i|t|f|regoperatorsend
2452|regclassrecv|2281|2205|f|i|t|f|regclassrecv
2453|regclasssend|2205|17|f|i|t|f|regclasssend
2454|regtyperecv|2281|2206|f|i|t|f|regtyperecv
2455|regtypesend|2206|17|f|i|t|f|regtypesend
2456|bit_recv|2281 26 23|1560|f|i|t|f|bit_recv
2457|bit_send|1560|17|f|i|t|f|bit_send
2458|varbit_recv|2281 26 23|1562|f|i|t|f|varbit_recv
2459|varbit_send|1562|17|f|i|t|f|varbit_send
2460|numeric_recv|2281 26 23|1700|f|i|t|f|numeric_recv
2461|numeric_send|1700|17|f|i|t|f|numeric_send";

const FUNCTIONS_2: &str = "2468|date_recv|2281|1082|f|i|t|f|date_recv
2469|date_send|1082|17|f|i|t|f|date_send
2470|time_recv|2281 26 23|1083|f|i|t|f|time_recv
2471|time_send|1083|17|f|i|t|f|time_send
2472|timetz_recv|2281 26 23|1266|f|i|t|f|timetz_recv
2473|timetz_send|1266|17|f|i|t|f|timetz_send
2474|timestamp_recv|2281 26 23|1114|f|i|t|f|timestamp_recv
2475|timestamp_send|1114|17|f|i|t|f|timestamp_send
2476|timestamptz_recv|2281 26 23|1184|f|i|t|f|timestamptz_recv
2477|timestamptz_send|1184|17|f|i|t|f|timestamptz_send
2478|interval_recv|2281 26 23|1186|f|i|t|f|interval_recv
2479|interval_send|1186|17|f|i|t|f|interval_send
2480|lseg_recv|2281|601|f|i|t|f|lseg_recv
2481|lseg_send|601|17|f|i|t|f|lseg_send
2482|path_recv|2281|602|f|i|t|f|path_recv
2483|path_send|602|17|f|i|t|f|path_send
2484|box_recv|2281|603|f|i|t|f|box_recv
2485|box_send|603|17|f|i|t|f|box_send
2486|poly_recv|2281|604|f|i|t|f|poly_recv
2487|poly_send|604|17|f|i|t|f|poly_send
2488|line_recv|2281|628|f|i|t|f|line_recv
2489|line_send|628|17|f|i|t|f|line_send
2490|circle_recv|2281|718|f|i|t|f|circle_recv
2491|circle_send|718|17|f|i|t|f|circle_send
2492|cash_recv|2281|790|f|i|t|f|cash_recv
2493|cash_send|790|17|f|i|t|f|cash_send
2494|macaddr_recv|2281|829|f|i|t|f|macaddr_recv
2495|macaddr_send|829|17|f|i|t|f|macaddr_send
2496|inet_recv|2281|869|f|i|t|f|inet_recv
2497|inet_send|869|17|f|i|t|f|inet_send
2498|cidr_recv|2281|650|f|i|t|f|cidr_recv
2499|cidr_send|650|17|f|i|t|f|cidr_send
2500|cstring_recv|2281|2275|f|s|t|f|cstring_recv
2501|cstring_send|2275|17|f|s|t|f|cstring_send
2502|anyarray_recv|2281|2277|f|s|t|f|anyarray_recv
2503|anyarray_send|2277|17|f|s|t|f|anyarray_send
2597|domain_in|2275 26 23|2276|f|s|f|f|domain_in
2598|domain_recv|2281 26 23|2276|f|s|f|f|domain_recv
2777|anynonarray_in|2275|2776|f|i|t|f|anynonarray_in
2778|anynonarray_out|2776|2275|f|i|t|f|anynonarray_out
2893|xml_in|2275|142|f|s|t|f|xml_in
2894|xml_out|142|2275|f|i|t|f|xml_out
2898|xml_recv|2281|142|f|s|t|f|xml_recv
2899|xml_send|142|17|f|s|t|f|xml_send
2902|varbittypmodin|1263|23|f|i|t|f|varbittypmodin
2903|intervaltypmodin|1263|23|f|i|t|f|intervaltypmodin
2904|intervaltypmodout|23|2275|f|i|t|f|intervaltypmodout
2905|timestamptypmodin|1263|23|f|i|t|f|timestamptypmodin
2906|timestamptypmodout|23|2275|f|i|t|f|timestamptypmodout
2907|timestamptztypmodin|1263|23|f|i|t|f|timestamptztypmodin
2908|timestamptztypmodout|23|2275|f|i|t|f|timestamptztypmodout
2909|timetypmodin|1263|23|f|i|t|f|timetypmodin
2910|timetypmodout|23|2275|f|i|t|f|timetypmodout
2911|timetztypmodin|1263|23|f|i|t|f|timetztypmodin
2912|timetztypmodout|23|2275|f|i|t|f|timetztypmodout
2913|bpchartypmodin|1263|23|f|i|t|f|bpchartypmodin
2914|bpchartypmodout|23|2275|f|i|t|f|bpchartypmodout
2915|varchartypmodin|1263|23|f|i|t|f|varchartypmodin
2916|varchartypmodout|23|2275|f|i|t|f|varchartypmodout
2917|numerictypmodin|1263|23|f|i|t|f|numerictypmodin
2918|numerictypmodout|23|2275|f|i|t|f|numerictypmodout
2919|bittypmodin|1263|23|f|i|t|f|bittypmodin
2920|bittypmodout|23|2275|f|i|t|f|bittypmodout
2921|varbittypmodout|23|2275|f|i|t|f|varbittypmodout
2939|txid_snapshot_in|2275|2970|f|i|t|f|pg_snapshot_in
2940|txid_snapshot_out|2970|2275|f|i|t|f|pg_snapshot_out
2941|txid_snapshot_recv|2281|2970|f|i|t|f|pg_snapshot_recv
2942|txid_snapshot_send|2970|17|f|i|t|f|pg_snapshot_send
2952|uuid_in|2275|2950|f|i|t|f|uuid_in
2953|uuid_out|2950|2275|f|i|t|f|uuid_out
2961|uuid_recv|2281|2950|f|i|t|f|uuid_recv
2962|uuid_send|2950|17|f|i|t|f|uuid_send
3116|fdw_handler_in|2275|3115|f|i|f|f|fdw_handler_in
3117|fdw_handler_out|3115|2275|f|i|t|f|fdw_handler_out
3120|void_recv|2281|2278|f|i|t|f|void_recv
3121|void_send|2278|17|f|i|t|f|void_send
3229|pg_lsn_in|2275|3220|f|i|t|f|pg_lsn_in
3230|pg_lsn_out|3220|2275|f|i|t|f|pg_lsn_out
3238|pg_lsn_recv|2281|3220|f|i|t|f|pg_lsn_recv
3239|pg_lsn_send|3220|17|f|i|t|f|pg_lsn_send
3311|tsm_handler_in|2275|3310|f|i|f|f|tsm_handler_in
3312|tsm_handler_out|3310|2275|f|i|t|f|tsm_handler_out
3355|pg_ndistinct_in|2275|3361|f|i|t|f|pg_ndistinct_in
3356|pg_ndistinct_out|3361|2275|f|i|t|f|pg_ndistinct_out
3357|pg_ndistinct_recv|2281|3361|f|s|t|f|pg_ndistinct_recv
3358|pg_ndistinct_send|3361|17|f|s|t|f|pg_ndistinct_send
3404|pg_dependencies_in|2275|3402|f|i|t|f|pg_dependencies_in
3405|pg_dependencies_out|3402|2275|f|i|t|f|pg_dependencies_out
3406|pg_dependencies_recv|2281|3402|f|s|t|f|pg_dependencies_recv
3407|pg_dependencies_send|3402|17|f|s|t|f|pg_dependencies_send
3446|macaddr8_recv|2281|774|f|i|t|f|macaddr8_recv
3447|macaddr8_send|774|17|f|i|t|f|macaddr8_send
3504|anyenum_in|2275|3500|f|i|t|f|anyenum_in
3505|anyenum_out|3500|2275|f|s|t|f|anyenum_out
3506|enum_in|2275 26|3500|f|s|t|f|enum_in
3507|enum_out|3500|2275|f|s|t|f|enum_out
3532|enum_recv|2281 26|3500|f|s|t|f|enum_recv
3533|enum_send|3500|17|f|s|t|f|enum_send
3594|event_trigger_in|2275|3838|f|i|f|f|event_trigger_in
3595|event_trigger_out|3838|2275|f|i|t|f|event_trigger_out
3610|tsvectorin|2275|3614|f|i|t|f|tsvectorin
3611|tsvectorout|3614|2275|f|i|t|f|tsvectorout
3612|tsqueryin|2275|3615|f|i|t|f|tsqueryin
3613|tsqueryout|3615|2275|f|i|t|f|tsqueryout
3638|tsvectorsend|3614|17|f|i|t|f|tsvectorsend
3639|tsvectorrecv|2281|3614|f|i|t|f|tsvectorrecv
3640|tsquerysend|3615|17|f|i|t|f|tsquerysend
3641|tsqueryrecv|2281|3615|f|i|t|f|tsqueryrecv
3646|gtsvectorin|2275|3642|f|i|t|f|gtsvectorin
3647|gtsvectorout|3642|2275|f|i|t|f|gtsvectorout
3688|ts_typanalyze|2281|16|f|s|t|f|ts_typanalyze
3736|regconfigin|2275|3734|f|s|t|f|regconfigin
3737|regconfigout|3734|2275|f|s|t|f|regconfigout
3738|regconfigrecv|2281|3734|f|i|t|f|regconfigrecv
3739|regconfigsend|3734|17|f|i|t|f|regconfigsend
3771|regdictionaryin|2275|3769|f|s|t|f|regdictionaryin
3772|regdictionaryout|3769|2275|f|s|t|f|regdictionaryout
3773|regdictionaryrecv|2281|3769|f|i|t|f|regdictionaryrecv
3774|regdictionarysend|3769|17|f|i|t|f|regdictionarysend
3803|jsonb_send|3802|17|f|i|t|f|jsonb_send
3804|jsonb_out|3802|2275|f|i|t|f|jsonb_out
3805|jsonb_recv|2281|3802|f|i|t|f|jsonb_recv
3806|jsonb_in|2275|3802|f|i|t|f|jsonb_in
3816|array_typanalyze|2281|16|f|s|t|f|array_typanalyze
3832|anyrange_in|2275 26 23|3831|f|s|t|f|anyrange_in
3833|anyrange_out|3831|2275|f|s|t|f|anyrange_out
3834|range_in|2275 26 23|3831|f|s|t|f|range_in
3835|range_out|3831|2275|f|s|t|f|range_out
3836|range_recv|2281 26 23|3831|f|s|t|f|range_recv
3837|range_send|3831|17|f|s|t|f|range_send
3916|range_typanalyze|2281|16|f|s|t|f|range_typanalyze
4001|jsonpath_in|2275|4072|f|i|t|f|jsonpath_in
4002|jsonpath_recv|2281|4072|f|i|t|f|jsonpath_recv
4003|jsonpath_out|4072|2275|f|i|t|f|jsonpath_out
4004|jsonpath_send|4072|17|f|i|t|f|jsonpath_send
4084|regnamespacein|2275|4089|f|s|t|f|regnamespacein
4085|regnamespaceout|4089|2275|f|s|t|f|regnamespaceout
4087|regnamespacerecv|2281|4089|f|i|t|f|regnamespacerecv
4088|regnamespacesend|4089|17|f|i|t|f|regnamespacesend
4092|regroleout|4096|2275|f|s|t|f|regroleout
4094|regrolerecv|2281|4096|f|i|t|f|regrolerecv
4095|regrolesend|4096|17|f|i|t|f|regrolesend
4098|regrolein|2275|4096|f|s|t|f|regrolein
4110|macaddr8_in|2275|774|f|i|t|f|macaddr8_in
4111|macaddr8_out|774|2275|f|i|t|f|macaddr8_out
4193|regcollationin|2275|4191|f|s|t|f|regcollationin
4194|regcollationout|4191|2275|f|s|t|f|regcollationout
4196|regcollationrecv|2281|4191|f|i|t|f|regcollationrecv
4197|regcollationsend|4191|17|f|i|t|f|regcollationsend
4226|anycompatiblemultirange_in|2275 26 23|4538|f|s|t|f|anycompatiblemultirange_in
4227|anycompatiblemultirange_out|4538|2275|f|s|t|f|anycompatiblemultirange_out
4229|anymultirange_in|2275 26 23|4537|f|s|t|f|anymultirange_in
4230|anymultirange_out|4537|2275|f|s|t|f|anymultirange_out
4231|multirange_in|2275 26 23|4537|f|s|t|f|multirange_in
4232|multirange_out|4537|2275|f|s|t|f|multirange_out
4233|multirange_recv|2281 26 23|4537|f|s|t|f|multirange_recv
4234|multirange_send|4537|17|f|s|t|f|multirange_send
4242|multirange_typanalyze|2281|16|f|s|t|f|multirange_typanalyze
4596|brin_bloom_summary_in|2275|4600|f|i|t|f|brin_bloom_summary_in
4597|brin_bloom_summary_out|4600|2275|f|i|t|f|brin_bloom_summary_out
4598|brin_bloom_summary_recv|2281|4600|f|s|t|f|brin_bloom_summary_recv
4599|brin_bloom_summary_send|4600|17|f|s|t|f|brin_bloom_summary_send
4638|brin_minmax_multi_summary_in|2275|4601|f|i|t|f|brin_minmax_multi_summary_in
4639|brin_minmax_multi_summary_out|4601|2275|f|i|t|f|brin_minmax_multi_summary_out
4640|brin_minmax_multi_summary_recv|2281|4601|f|s|t|f|brin_minmax_multi_summary_recv
4641|brin_minmax_multi_summary_send|4601|17|f|s|t|f|brin_minmax_multi_summary_send
5018|pg_mcv_list_in|2275|5017|f|i|t|f|pg_mcv_list_in
5019|pg_mcv_list_out|5017|2275|f|i|t|f|pg_mcv_list_out
5020|pg_mcv_list_recv|2281|5017|f|s|t|f|pg_mcv_list_recv
5021|pg_mcv_list_send|5017|17|f|s|t|f|pg_mcv_list_send
5055|pg_snapshot_in|2275|5038|f|i|t|f|pg_snapshot_in
5056|pg_snapshot_out|5038|2275|f|i|t|f|pg_snapshot_out
5057|pg_snapshot_recv|2281|5038|f|i|t|f|pg_snapshot_recv
5058|pg_snapshot_send|5038|17|f|i|t|f|pg_snapshot_send
5070|xid8in|2275|5069|f|i|t|f|xid8in
5081|xid8out|5069|2275|f|i|t|f|xid8out
5082|xid8recv|2281|5069|f|i|t|f|xid8recv
5083|xid8send|5069|17|f|i|t|f|xid8send
5086|anycompatible_in|2275|5077|f|i|t|f|anycompatible_in
5087|anycompatible_out|5077|2275|f|i|t|f|anycompatible_out
5088|anycompatiblearray_in|2275|5078|f|i|t|f|anycompatiblearray_in
5089|anycompatiblearray_out|5078|2275|f|s|t|f|anycompatiblearray_out
5090|anycompatiblearray_recv|2281|5078|f|s|t|f|anycompatiblearray_recv
5091|anycompatiblearray_send|5078|17|f|s|t|f|anycompatiblearray_send
5092|anycompatiblenonarray_in|2275|5079|f|i|t|f|anycompatiblenonarray_in
5093|anycompatiblenonarray_out|5079|2275|f|i|t|f|anycompatiblenonarray_out
5094|anycompatiblerange_in|2275 26 23|5080|f|s|t|f|anycompatiblerange_in
5095|anycompatiblerange_out|5080|2275|f|s|t|f|anycompatiblerange_out
6098|jsonb_subscript_handler|2281|2281|f|i|t|f|jsonb_subscript_handler
6179|array_subscript_handler|2281|2281|f|i|t|f|array_subscript_handler
6180|raw_array_subscript_handler|2281|2281|f|i|t|f|raw_array_subscript_handler";

/// The `pg_proc` lines.
pub fn procs() -> impl Iterator<Item = &'static str> { FUNCTIONS_1.lines().chain(FUNCTIONS_2.lines()) }
