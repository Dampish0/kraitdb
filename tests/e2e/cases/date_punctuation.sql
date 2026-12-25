-- Quotes, brackets and other punctuation only end a field of a date.
SELECT '''2012-01-02'''::date, '"2012-01-02"'::date, '(2012-01-02)'::date, '2012-01-02;'::date, '2012_01_02'::date, '/2012-01-02:'::date, '''January'' 2, 2012'::date;
SELECT '''2012-01-02 10:00:00'''::timestamp, '2012-01-02 @ 10:00'::timestamp, '2012-01-02 ''10:00'''::timestamp, '[2012-01-02T10:00:00]'::timestamp, '(infinity)'::timestamp;
SELECT '''2012-01-02 10:00:00+02'''::timestamptz AT TIME ZONE 'UTC', '"2012-01-02 10:00:00 America/New_York"'::timestamptz AT TIME ZONE 'UTC', '2012-01-02 10:00:00-05:30;'::timestamptz AT TIME ZONE 'UTC', '2012-07-02 10:00:00 America/Port-au-Prince'::timestamptz AT TIME ZONE 'UTC';
SELECT '?10:00?'::time, '10:00 $'::time, '10:00:00''+02'::timetz;
SELECT '''1 day'''::interval, '1 day; 2 hours'::interval, '1 day, 2 hours'::interval, '1,day'::interval, '1:00 ''ago'''::interval, '@ 1 day!'::interval;
SELECT '[''2012-01-02'', ''2012-01-04'']'::daterange, '[''2012-01-02 10:00'', ''2012-01-04 11:00'')'::tsrange, '{[''2012-01-02'', ''2012-01-04'']}'::datemultirange;
SELECT '#'::date;
SELECT ''''::date;
SELECT '2012-01-02 -'::date;
SELECT '2012-01-02 +'::date;
SELECT '2012-01-02.'::date;
SELECT '.2012-01-02'::date;
SELECT '2012''-01-02'::date;
SELECT '2012-01-02€'::date;
SELECT '''P1D'''::interval;
SELECT 'a''b'::interval;
