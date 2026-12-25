//! Captured with PostgreSQL 17.11, ISO MDY, UTC, postgres interval style.
use super::*;

#[test]
fn epoch_date() {
    let v = Temporal::recv(Date, &[0, 0, 0, 0]);
    assert!(v.map(|d| d.format(Zone::UTC)).ok().as_deref() == Some("2000-01-01"));
}

fn session() -> Session {
    Session { zone: Zone::UTC, now: 0 }
}

// SELECT v, encode(<type>_send(v),'hex') FROM (SELECT input::<type> v) q
#[test]
fn text_and_binary() {
    let rows = [
        (Date, "J0", "4714-11-24 BC", "ffda97a7"),
        (Date, "J2451187", "1999-01-08", "fffffe9a"),
        (Date, "J2451545", "2000-01-01", "00000000"),
        (Date, "0001-01-01 BC", "0001-01-01 BC", "fff4da8b"),
        (Date, "0044-03-15 BC", "0044-03-15 BC", "fff49d7b"),
        (Date, "0001-01-01 AD", "0001-01-01", "fff4dbf9"),
        (Date, "0100-03-01", "0100-03-01", "fff56973"),
        (Date, "0400-02-29", "0400-02-29", "fff71577"),
        (Date, "1582-10-10", "1582-10-10", "fffdacbb"),
        (Date, "1600-02-29", "1600-02-29", "fffdc58a"),
        (Date, "1900-02-28", "1900-02-28", "ffff718e"),
        (Date, "1970-01-01", "1970-01-01", "ffffd533"),
        (Date, "1999-12-31", "1999-12-31", "ffffffff"),
        (Date, "2000-01-01", "2000-01-01", "00000000"),
        (Date, "2000-02-29", "2000-02-29", "0000003b"),
        (Date, "2024-02-29", "2024-02-29", "00002279"),
        (Date, "2100-03-01", "2100-03-01", "00008ee8"),
        (Date, "5874897-12-31", "5874897-12-31", "7fda970c"),
        (Date, "epoch", "1970-01-01", "ffffd533"),
        (Date, "infinity", "infinity", "7fffffff"),
        (Date, "-infinity", "-infinity", "80000000"),
        (Date, "2024.060", "2024-02-29", "00002279"),
        (Date, "2024-060", "2024-02-29", "00002279"),
        (Date, "2024 060", "2024-02-29", "00002279"),
        (Date, "2023.366", "2024-01-01", "0000223e"),
        (Date, "01/08/99", "1999-01-08", "fffffe9a"),
        (Date, "1/2/03", "2003-01-02", "00000449"),
        (Date, "1/1/69", "2069-01-01", "00006273"),
        (Date, "1/1/70", "1970-01-01", "ffffd533"),
        (Date, "12-31-1999", "1999-12-31", "ffffffff"),
        (Date, "3.04.2005", "2005-03-04", "00000761"),
        (Date, "1999/01/08", "1999-01-08", "fffffe9a"),
        (Date, "2000.01.01", "2000-01-01", "00000000"),
        (Date, "Thursday, February 29, 2024", "2024-02-29", "00002279"),
        (Date, "Sat Jan 8 1999", "1999-01-08", "fffffe9a"),
        (Date, "January 8, 99", "1999-01-08", "fffffe9a"),
        (Date, "8 Jan 1999", "1999-01-08", "fffffe9a"),
        (Date, "08-Jan-99", "1999-01-08", "fffffe9a"),
        (Date, "1999-Jan-08", "1999-01-08", "fffffe9a"),
        (Date, "2024 feb 29", "2024-02-29", "00002279"),
        (Date, "19990108", "1999-01-08", "fffffe9a"),
        (Date, "990108", "1999-01-08", "fffffe9a"),
        (Date, "2024-02-29 24:00", "2024-02-29", "00002279"),
        (Date, "2024-02-29T23:00:00+05", "2024-02-29", "00002279"),
        (Time, "allballs", "00:00:00", "0000000000000000"),
        (Time, "00:00", "00:00:00", "0000000000000000"),
        (Time, "1:2:3.4", "01:02:03.4", "00000000ddee9340"),
        (Time, "12:00 AM", "00:00:00", "0000000000000000"),
        (Time, "12:00 pm", "12:00:00", "0000000a0eebb000"),
        (Time, "1:30:45 PM", "13:30:45", "0000000b5377cb40"),
        (Time, "04:05:06.789", "04:05:06.789", "000000036c97ca88"),
        (Time, "12:01.5", "00:12:01.5", "000000002b013760"),
        (Time, "04:05:06.0000005", "04:05:06", "000000036c8bc080"),
        (Time, "04:05:06.0000015", "04:05:06.000002", "000000036c8bc082"),
        (Time, "04:05:06.1234565", "04:05:06.123456", "000000036c8da2c0"),
        (Time, "04:05:06.1234567", "04:05:06.123457", "000000036c8da2c1"),
        (Time, "04:05:59.9999999", "04:06:00", "000000036fc3ba00"),
        (Time, "23:59:60", "24:00:00", "000000141dd76000"),
        (Time, "24:00:00", "24:00:00", "000000141dd76000"),
        (Time, "11:22:33+05", "11:22:33", "0000000988fd3040"),
        (Time, "04:05:06Z", "04:05:06", "000000036c8bc080"),
        (Time, "040506", "04:05:06", "000000036c8bc080"),
        (Time, "0405", "04:05:00", "000000036c303300"),
        (Time, "2024-01-01 10:11:12", "10:11:12", "0000000889d25000"),
        (Time, "00:00:00.000001", "00:00:00.000001", "0000000000000001"),
        (Time, "23:59:59.999999", "23:59:59.999999", "000000141dd75fff"),
        (Time, "12:00:60.5", "12:01:00.5", "0000000a1286d820"),
        (Timestamp, "epoch", "1970-01-01 00:00:00", "fffca2fec4c82000"),
        (Timestamp, "infinity", "infinity", "7fffffffffffffff"),
        (Timestamp, "-infinity", "-infinity", "8000000000000000"),
        (Timestamp, "J0", "4714-11-24 00:00:00 BC", "fd0f7cc1411fa000"),
        (Timestamp, "1999-12-31 23:59:59.999999", "1999-12-31 23:59:59.999999", "ffffffffffffffff"),
        (Timestamp, "2000-01-01", "2000-01-01 00:00:00", "0000000000000000"),
        (Timestamp, "2000-01-01 00:00:00.000001", "2000-01-01 00:00:00.000001", "0000000000000001"),
        (Timestamp, "2024-02-29T12:34:56.123456Z", "2024-02-29 12:34:56.123456", "0002b58341685e40"),
        (Timestamp, "2024-01-01 23:59:59.9999999", "2024-01-02 00:00:00", "0002b0e9f2c0a000"),
        (Timestamp, "2024-02-29 24:00", "2024-03-01 00:00:00", "0002b58cd363c000"),
        (Timestamp, "2024-02-29 11:15 AM", "2024-02-29 11:15:00", "0002b58223895500"),
        (Timestamp, "Jan 8, 1999 04:05 PM", "1999-01-08 16:05:00", "ffffe3ebbfeba300"),
        (Timestamp, "2024-02-29 13:45:00+05:30", "2024-02-29 13:45:00", "0002b5843bfa6f00"),
        (Timestamp, "0001-01-01 01:02:03 BC", "0001-01-01 01:02:03 BC", "ff1fc63df99998c0"),
        (Timestamp, "294276-12-31 23:59:59.999999", "294276-12-31 23:59:59.999999", "7fffff5bb3b29fff"),
        (Timestamp, "20240101T123456", "2024-01-01 12:34:56", "0002b0e060c35c00"),
        (Timestamp, "2024.060 12:00", "2024-02-29 12:00:00", "0002b582c4781000"),
        (Timestamp, "J2451187.5", "1999-01-08 12:00:00", "ffffe3e853bb7000"),
        (Timestamptz, "epoch", "1970-01-01 00:00:00+00", "fffca2fec4c82000"),
        (Timestamptz, "infinity", "infinity", "7fffffffffffffff"),
        (Timestamptz, "-infinity", "-infinity", "8000000000000000"),
        (Timestamptz, "J0", "4714-11-24 00:00:00+00 BC", "fd0f7cc1411fa000"),
        (Timestamptz, "1999-12-31 23:59:59.999999Z", "1999-12-31 23:59:59.999999+00", "ffffffffffffffff"),
        (Timestamptz, "2000-01-01", "2000-01-01 00:00:00+00", "0000000000000000"),
        (Timestamptz, "2024-02-29 13:45:00+05:30", "2024-02-29 08:15:00+00", "0002b57f9fce6900"),
        (Timestamptz, "2024-02-29T13:45:00+0530", "2024-02-29 08:15:00+00", "0002b57f9fce6900"),
        (Timestamptz, "2024-02-29T13:45:00-03", "2024-02-29 16:45:00+00", "0002b586bfb55b00"),
        (Timestamptz, "2024-02-29 00:00:00+15:59", "2024-02-28 08:01:00+00", "0002b56b4fe5a700"),
        (Timestamptz, "2024-02-29 13:45:00 UTC", "2024-02-29 13:45:00+00", "0002b5843bfa6f00"),
        (Timestamptz, "2024-02-29 13:45:00 GMT", "2024-02-29 13:45:00+00", "0002b5843bfa6f00"),
        (Timestamptz, "2024-02-29 13:45:00 Z", "2024-02-29 13:45:00+00", "0002b5843bfa6f00"),
        (Timestamptz, "2024-02-29 13:45:00 UTC+3", "2024-02-29 16:45:00+00", "0002b586bfb55b00"),
        (Timestamptz, "2024-01-01 00:00:00-02:30:15", "2024-01-01 02:30:15+00", "0002b0d7ee3f3bc0"),
        (Timestamptz, "0001-01-01 01:02:03+00 BC", "0001-01-01 01:02:03+00 BC", "ff1fc63df99998c0"),
        (Timestamptz, "294276-12-31 23:59:59.999999+00", "294276-12-31 23:59:59.999999+00", "7fffff5bb3b29fff"),
        (Timestamptz, "20240101T123456Z", "2024-01-01 12:34:56+00", "0002b0e060c35c00"),
        (Interval, "0", "00:00:00", "00000000000000000000000000000000"),
        (Interval, "@ 0", "00:00:00", "00000000000000000000000000000000"),
        (Interval, "1", "00:00:01", "00000000000f42400000000000000000"),
        (Interval, "1 year 2 mons 3 days 04:05:06.789", "1 year 2 mons 3 days 04:05:06.789", "000000036c97ca88000000030000000e"),
        (Interval, "@ 1 year 2 mons 3 days 4 hours 5 mins 6.789 secs ago", "-1 years -2 mons -3 days -04:05:06.789", "fffffffc93683578fffffffdfffffff2"),
        (Interval, "@ 1 day ago", "-1 days", "0000000000000000ffffffff00000000"),
        (Interval, "1 mon", "1 mon", "00000000000000000000000000000001"),
        (Interval, "30 days", "30 days", "00000000000000000000001e00000000"),
        (Interval, "29 days", "29 days", "00000000000000000000001d00000000"),
        (Interval, "-1 day 2 hours", "-1 days +02:00:00", "00000001ad274800ffffffff00000000"),
        (Interval, "-1 year 2 days -1 second", "-1 years +2 days -00:00:01", "fffffffffff0bdc000000002fffffff4"),
        (Interval, "-1 year -2 days 1 second", "-1 years -2 days +00:00:01", "00000000000f4240fffffffefffffff4"),
        (Interval, "-1 month 2 days", "-1 mons +2 days", "000000000000000000000002ffffffff"),
        (Interval, "1.5 months", "1 mon 15 days", "00000000000000000000000f00000001"),
        (Interval, "1.5 years", "1 year 6 mons", "00000000000000000000000000000012"),
        (Interval, "1.2 weeks", "8 days 09:36:00", "000000080befc0000000000800000000"),
        (Interval, "1.25 days", "1 day 06:00:00", "000000050775d8000000000100000000"),
        (Interval, "2.5 hours", "02:30:00", "0000000218711a000000000000000000"),
        (Interval, "1.5 minutes", "00:01:30", "00000000055d4a800000000000000000"),
        (Interval, "1.0000015 seconds", "00:00:01.000001", "00000000000f42410000000000000000"),
        (Interval, "0.0000005 seconds", "00:00:00", "00000000000000000000000000000000"),
        (Interval, "123 ms", "00:00:00.123", "000000000001e0780000000000000000"),
        (Interval, "500 us", "00:00:00.0005", "00000000000001f40000000000000000"),
        (Interval, "12:34", "12:34:00", "0000000a88839e000000000000000000"),
        (Interval, "45:00:00", "45:00:00", "00000025b7f3d4000000000000000000"),
        (Interval, "-01:02:03.4", "-01:02:03.4", "ffffffff22116cc00000000000000000"),
        (Interval, "1-2", "1 year 2 mons", "0000000000000000000000000000000e"),
        (Interval, "3 4:05:06", "3 days 04:05:06", "000000036c8bc0800000000300000000"),
        (Interval, "-1-2 3 4:05:06", "-1 years -2 mons +3 days 04:05:06", "000000036c8bc08000000003fffffff2"),
        (Interval, "P1Y2M3DT4H5M6S", "1 year 2 mons 3 days 04:05:06", "000000036c8bc080000000030000000e"),
        (Interval, "PT0.5S", "00:00:00.5", "000000000007a1200000000000000000"),
        (Interval, "P2W", "14 days", "00000000000000000000000e00000000"),
        (Interval, "P1.5Y", "1 year 6 mons", "00000000000000000000000000000012"),
        (Interval, "P0001-02-03T04:05:06", "1 year 2 mons 3 days 04:05:06", "000000036c8bc080000000030000000e"),
        (Interval, "P00010203T040506", "1 year 2 mons 3 days 04:05:06", "000000036c8bc080000000030000000e"),
        (Interval, "P-1Y2M", "-10 mons", "000000000000000000000000fffffff6"),
        (Interval, "-2147483648 days", "-2147483648 days", "00000000000000008000000000000000"),
        (Interval, "2147483647 mons", "178956970 years 7 mons", "0000000000000000000000007fffffff"),
        (Interval, "9223372036854775807 microseconds", "2562047788:00:54.775807", "7fffffffffffffff0000000000000000"),
        (Interval, "-9223372036854775808 microseconds", "-2562047788:00:54.775808", "80000000000000000000000000000000"),
        (Interval, "infinity", "infinity", "7fffffffffffffff7fffffff7fffffff"),
        (Interval, "-infinity", "-infinity", "80000000000000008000000080000000"),
        (Interval, "1 decade", "10 years", "00000000000000000000000000000078"),
        (Interval, "1 century", "100 years", "000000000000000000000000000004b0"),
        (Interval, "1 millennium", "1000 years", "00000000000000000000000000002ee0"),
        (Interval, "2 weeks 3 days", "17 days", "00000000000000000000001100000000"),
        (Interval, "1min 30sec", "00:01:30", "00000000055d4a800000000000000000"),
        (Interval, "04:05:06.0000015", "04:05:06.000002", "000000036c8bc0820000000000000000"),
    ];
    for (kind,input,output,bytes) in rows {
        let v = session().parse(kind,input);
        if let Ok(value) = v {
            let code = value.send();
            let mut hex = String::new();
            for byte in &code { hex.push_str(&format!("{:02x}",byte)); }
            assert!(value.format(Zone::UTC) == output, "{} got {}",input,value.format(Zone::UTC));
            assert!(hex == bytes, "{} got {}",input,hex);
            assert!(Temporal::recv(kind,&code).ok() == Some(value));
            assert!(session().parse(kind,output).ok().map(|x| x.send()) == Some(code), "{}",output);
        } else {
            assert!(false, "failed to parse {}", input);
        }
    }
}

fn extract_cases(kind: Kind, src: &str, rows: &[(&str,&str,&str)]) {
    let v = session().parse(kind,src);
    if let Ok(value) = v {
        for (f,n,p) in rows {
            let numeric = value.extract(f,Zone::UTC);
            let float = value.date_part(f,Zone::UTC);
            let scale = n.split_once('.').map(|x| x.1.len() as u32).unwrap_or(0);
            let want = if n.is_empty() { None } else { Some((n.to_string(),scale)) };
            assert!(numeric.ok() == Some(want), "{} {} expected {}",src,f,n);
            let expected = if p.is_empty() { None } else { p.parse::<f64>().ok() };
            assert!(float.ok() == Some(expected), "date_part {} {} expected {}",src,f,p);
        }
    } else { assert!(false, "{}",src); }
}

// SELECT extract(field FROM v), date_part('field',v)
#[test]
fn extraction() {
    extract_cases(Date, "2024-02-29", &[
        ("century", "21", "21"),
        ("day", "29", "29"),
        ("decade", "202", "202"),
        ("dow", "4", "4"),
        ("doy", "60", "60"),
        ("epoch", "1709164800", "1709164800"),
        ("isodow", "4", "4"),
        ("isoyear", "2024", "2024"),
        ("julian", "2460370", "2460370"),
        ("millennium", "3", "3"),
        ("month", "2", "2"),
        ("quarter", "1", "1"),
        ("week", "9", "9"),
        ("year", "2024", "2024"),
    ]);
    extract_cases(Date, "0001-01-01 BC", &[
        ("century", "-1", "-1"),
        ("day", "1", "1"),
        ("decade", "0", "0"),
        ("dow", "6", "6"),
        ("doy", "1", "1"),
        ("epoch", "-62167219200", "-62167219200"),
        ("isodow", "6", "6"),
        ("isoyear", "-2", "-2"),
        ("julian", "1721060", "1721060"),
        ("millennium", "-1", "-1"),
        ("month", "1", "1"),
        ("quarter", "1", "1"),
        ("week", "52", "52"),
        ("year", "-1", "-1"),
    ]);
    extract_cases(Date, "2016-01-01", &[
        ("century", "21", "21"),
        ("day", "1", "1"),
        ("decade", "201", "201"),
        ("dow", "5", "5"),
        ("doy", "1", "1"),
        ("epoch", "1451606400", "1451606400"),
        ("isodow", "5", "5"),
        ("isoyear", "2015", "2015"),
        ("julian", "2457389", "2457389"),
        ("millennium", "3", "3"),
        ("month", "1", "1"),
        ("quarter", "1", "1"),
        ("week", "53", "53"),
        ("year", "2016", "2016"),
    ]);
    extract_cases(Date, "2019-12-30", &[
        ("century", "21", "21"),
        ("day", "30", "30"),
        ("decade", "201", "201"),
        ("dow", "1", "1"),
        ("doy", "364", "364"),
        ("epoch", "1577664000", "1577664000"),
        ("isodow", "1", "1"),
        ("isoyear", "2020", "2020"),
        ("julian", "2458848", "2458848"),
        ("millennium", "3", "3"),
        ("month", "12", "12"),
        ("quarter", "4", "4"),
        ("week", "1", "1"),
        ("year", "2019", "2019"),
    ]);
    extract_cases(Date, "infinity", &[
        ("century", "Infinity", "Infinity"),
        ("day", "", ""),
        ("decade", "Infinity", "Infinity"),
        ("dow", "", ""),
        ("doy", "", ""),
        ("epoch", "Infinity", "Infinity"),
        ("isodow", "", ""),
        ("isoyear", "Infinity", "Infinity"),
        ("julian", "Infinity", "Infinity"),
        ("millennium", "Infinity", "Infinity"),
        ("month", "", ""),
        ("quarter", "", ""),
        ("week", "", ""),
        ("year", "Infinity", "Infinity"),
    ]);
    extract_cases(Date, "-infinity", &[
        ("century", "-Infinity", "-Infinity"),
        ("day", "", ""),
        ("decade", "-Infinity", "-Infinity"),
        ("dow", "", ""),
        ("doy", "", ""),
        ("epoch", "-Infinity", "-Infinity"),
        ("isodow", "", ""),
        ("isoyear", "-Infinity", "-Infinity"),
        ("julian", "-Infinity", "-Infinity"),
        ("millennium", "-Infinity", "-Infinity"),
        ("month", "", ""),
        ("quarter", "", ""),
        ("week", "", ""),
        ("year", "-Infinity", "-Infinity"),
    ]);
    extract_cases(Time, "24:00", &[
        ("epoch", "86400.000000", "86400"),
        ("hour", "24", "24"),
        ("microseconds", "0", "0"),
        ("milliseconds", "0.000", "0"),
        ("minute", "0", "0"),
        ("second", "0.000000", "0"),
    ]);
    extract_cases(Time, "13:45:06.789123", &[
        ("epoch", "49506.789123", "49506.789123"),
        ("hour", "13", "13"),
        ("microseconds", "6789123", "6789123"),
        ("milliseconds", "6789.123", "6789.123"),
        ("minute", "45", "45"),
        ("second", "6.789123", "6.789123"),
    ]);
    extract_cases(Timestamp, "2024-02-29 13:45:06.789123", &[
        ("century", "21", "21"),
        ("day", "29", "29"),
        ("decade", "202", "202"),
        ("dow", "4", "4"),
        ("doy", "60", "60"),
        ("epoch", "1709214306.789123", "1709214306.789123"),
        ("hour", "13", "13"),
        ("isodow", "4", "4"),
        ("isoyear", "2024", "2024"),
        ("julian", "2460370.57299524447916666667", "2460370.5729952445"),
        ("microseconds", "6789123", "6789123"),
        ("millennium", "3", "3"),
        ("milliseconds", "6789.123", "6789.123"),
        ("minute", "45", "45"),
        ("month", "2", "2"),
        ("quarter", "1", "1"),
        ("second", "6.789123", "6.789123"),
        ("week", "9", "9"),
        ("year", "2024", "2024"),
    ]);
    extract_cases(Timestamp, "1999-12-31 23:59:59.999999", &[
        ("century", "20", "20"),
        ("day", "31", "31"),
        ("decade", "199", "199"),
        ("dow", "5", "5"),
        ("doy", "365", "365"),
        ("epoch", "946684799.999999", "946684799.999999"),
        ("hour", "23", "23"),
        ("isodow", "5", "5"),
        ("isoyear", "1999", "1999"),
        ("julian", "2451544.99999999998842592593", "2451545"),
        ("microseconds", "59999999", "59999999"),
        ("millennium", "2", "2"),
        ("milliseconds", "59999.999", "59999.999"),
        ("minute", "59", "59"),
        ("month", "12", "12"),
        ("quarter", "4", "4"),
        ("second", "59.999999", "59.999999"),
        ("week", "52", "52"),
        ("year", "1999", "1999"),
    ]);
    extract_cases(Timestamp, "0001-01-01 01:02:03 BC", &[
        ("century", "-1", "-1"),
        ("day", "1", "1"),
        ("decade", "0", "0"),
        ("dow", "6", "6"),
        ("doy", "1", "1"),
        ("epoch", "-62167215477.000000", "-62167215477"),
        ("hour", "1", "1"),
        ("isodow", "6", "6"),
        ("isoyear", "-2", "-2"),
        ("julian", "1721060.04309027777777777778", "1721060.0430902778"),
        ("microseconds", "3000000", "3000000"),
        ("millennium", "-1", "-1"),
        ("milliseconds", "3000.000", "3000"),
        ("minute", "2", "2"),
        ("month", "1", "1"),
        ("quarter", "1", "1"),
        ("second", "3.000000", "3"),
        ("week", "52", "52"),
        ("year", "-1", "-1"),
    ]);
    extract_cases(Timestamp, "0044-03-15 12:00 BC", &[
        ("century", "-1", "-1"),
        ("day", "15", "15"),
        ("decade", "-5", "-5"),
        ("dow", "5", "5"),
        ("doy", "74", "74"),
        ("epoch", "-63517780800.000000", "-63517780800"),
        ("hour", "12", "12"),
        ("isodow", "5", "5"),
        ("isoyear", "-44", "-44"),
        ("julian", "1705428.50000000000000000000", "1705428.5"),
        ("microseconds", "0", "0"),
        ("millennium", "-1", "-1"),
        ("milliseconds", "0.000", "0"),
        ("minute", "0", "0"),
        ("month", "3", "3"),
        ("quarter", "1", "1"),
        ("second", "0.000000", "0"),
        ("week", "11", "11"),
        ("year", "-44", "-44"),
    ]);
    extract_cases(Timestamp, "2016-01-01", &[
        ("century", "21", "21"),
        ("day", "1", "1"),
        ("decade", "201", "201"),
        ("dow", "5", "5"),
        ("doy", "1", "1"),
        ("epoch", "1451606400.000000", "1451606400"),
        ("hour", "0", "0"),
        ("isodow", "5", "5"),
        ("isoyear", "2015", "2015"),
        ("julian", "2457389.0000000000000000000000000000", "2457389"),
        ("microseconds", "0", "0"),
        ("millennium", "3", "3"),
        ("milliseconds", "0.000", "0"),
        ("minute", "0", "0"),
        ("month", "1", "1"),
        ("quarter", "1", "1"),
        ("second", "0.000000", "0"),
        ("week", "53", "53"),
        ("year", "2016", "2016"),
    ]);
    extract_cases(Timestamp, "infinity", &[
        ("century", "Infinity", "Infinity"),
        ("day", "", ""),
        ("decade", "Infinity", "Infinity"),
        ("dow", "", ""),
        ("doy", "", ""),
        ("epoch", "Infinity", "Infinity"),
        ("hour", "", ""),
        ("isodow", "", ""),
        ("isoyear", "Infinity", "Infinity"),
        ("julian", "Infinity", "Infinity"),
        ("microseconds", "", ""),
        ("millennium", "Infinity", "Infinity"),
        ("milliseconds", "", ""),
        ("minute", "", ""),
        ("month", "", ""),
        ("quarter", "", ""),
        ("second", "", ""),
        ("week", "", ""),
        ("year", "Infinity", "Infinity"),
    ]);
    extract_cases(Timestamptz, "2024-02-29 13:45:06.789123+00", &[
        ("century", "21", "21"),
        ("day", "29", "29"),
        ("decade", "202", "202"),
        ("dow", "4", "4"),
        ("doy", "60", "60"),
        ("epoch", "1709214306.789123", "1709214306.789123"),
        ("hour", "13", "13"),
        ("isodow", "4", "4"),
        ("isoyear", "2024", "2024"),
        ("julian", "2460370.57299524447916666667", "2460370.5729952445"),
        ("microseconds", "6789123", "6789123"),
        ("millennium", "3", "3"),
        ("milliseconds", "6789.123", "6789.123"),
        ("minute", "45", "45"),
        ("month", "2", "2"),
        ("quarter", "1", "1"),
        ("second", "6.789123", "6.789123"),
        ("timezone", "0", "0"),
        ("timezone_hour", "0", "0"),
        ("timezone_minute", "0", "0"),
        ("week", "9", "9"),
        ("year", "2024", "2024"),
    ]);
    extract_cases(Interval, "1 year 2 mons 3 days 04:05:06.789123", &[
        ("century", "0", "0"),
        ("day", "3", "3"),
        ("decade", "0", "0"),
        ("epoch", "37015506.789123", "37015506.789123"),
        ("hour", "4", "4"),
        ("microseconds", "6789123", "6789123"),
        ("millennium", "0", "0"),
        ("milliseconds", "6789.123", "6789.123"),
        ("minute", "5", "5"),
        ("month", "2", "2"),
        ("quarter", "1", "1"),
        ("second", "6.789123", "6.789123"),
        ("year", "1", "1"),
    ]);
    extract_cases(Interval, "-1 year -5 mons -3 days -04:05:06.789123", &[
        ("century", "0", "0"),
        ("day", "-3", "-3"),
        ("decade", "0", "0"),
        ("epoch", "-44791506.789123", "-44791506.789123"),
        ("hour", "-4", "-4"),
        ("microseconds", "-6789123", "-6789123"),
        ("millennium", "0", "0"),
        ("milliseconds", "-6789.123", "-6789.123"),
        ("minute", "-5", "-5"),
        ("month", "-5", "-5"),
        ("quarter", "0", "0"),
        ("second", "-6.789123", "-6.789123"),
        ("year", "-1", "-1"),
    ]);
    extract_cases(Interval, "-2 mons", &[
        ("century", "0", "0"),
        ("day", "0", "0"),
        ("decade", "0", "0"),
        ("epoch", "-5184000.000000", "-5184000"),
        ("hour", "0", "0"),
        ("microseconds", "0", "0"),
        ("millennium", "0", "0"),
        ("milliseconds", "0.000", "0"),
        ("minute", "0", "0"),
        ("month", "-2", "-2"),
        ("quarter", "1", "1"),
        ("second", "0.000000", "0"),
        ("year", "0", "0"),
    ]);
    extract_cases(Interval, "infinity", &[
        ("century", "Infinity", "Infinity"),
        ("day", "Infinity", "Infinity"),
        ("decade", "Infinity", "Infinity"),
        ("epoch", "Infinity", "Infinity"),
        ("hour", "Infinity", "Infinity"),
        ("microseconds", "", ""),
        ("millennium", "Infinity", "Infinity"),
        ("milliseconds", "", ""),
        ("minute", "", ""),
        ("month", "", ""),
        ("quarter", "", ""),
        ("second", "", ""),
        ("year", "Infinity", "Infinity"),
    ]);
}

fn date_trunc_cases(kind: Kind, src: &str, rows: &[(&str,&str)]) {
    let v = session().parse(kind,src);
    if let Ok(value) = v {
        for (f,expected) in rows {
            let got = value.date_trunc(f,Zone::UTC).map(|x| x.format(Zone::UTC));
            assert!(got.ok().as_deref() == Some(*expected), "{} {} expected {}",src,f,expected);
        }
    } else { assert!(false, "{}",src); }
}

// SELECT date_trunc('field',v)
#[test]
fn truncation() {
    date_trunc_cases(Timestamp, "2024-02-29 13:45:06.789123", &[
        ("century", "2001-01-01 00:00:00"),
        ("day", "2024-02-29 00:00:00"),
        ("decade", "2020-01-01 00:00:00"),
        ("hour", "2024-02-29 13:00:00"),
        ("microseconds", "2024-02-29 13:45:06.789123"),
        ("millennium", "2001-01-01 00:00:00"),
        ("milliseconds", "2024-02-29 13:45:06.789"),
        ("minute", "2024-02-29 13:45:00"),
        ("month", "2024-02-01 00:00:00"),
        ("quarter", "2024-01-01 00:00:00"),
        ("second", "2024-02-29 13:45:06"),
        ("week", "2024-02-26 00:00:00"),
        ("year", "2024-01-01 00:00:00"),
    ]);
    date_trunc_cases(Timestamp, "1999-12-31 23:59:59.999999", &[
        ("century", "1901-01-01 00:00:00"),
        ("day", "1999-12-31 00:00:00"),
        ("decade", "1990-01-01 00:00:00"),
        ("hour", "1999-12-31 23:00:00"),
        ("microseconds", "1999-12-31 23:59:59.999999"),
        ("millennium", "1001-01-01 00:00:00"),
        ("milliseconds", "1999-12-31 23:59:59.999"),
        ("minute", "1999-12-31 23:59:00"),
        ("month", "1999-12-01 00:00:00"),
        ("quarter", "1999-10-01 00:00:00"),
        ("second", "1999-12-31 23:59:59"),
        ("week", "1999-12-27 00:00:00"),
        ("year", "1999-01-01 00:00:00"),
    ]);
    date_trunc_cases(Timestamp, "0001-01-01 01:02:03 BC", &[
        ("century", "0100-01-01 00:00:00 BC"),
        ("day", "0001-01-01 00:00:00 BC"),
        ("decade", "0001-01-01 00:00:00 BC"),
        ("hour", "0001-01-01 01:00:00 BC"),
        ("microseconds", "0001-01-01 01:02:03 BC"),
        ("millennium", "1000-01-01 00:00:00 BC"),
        ("milliseconds", "0001-01-01 01:02:03 BC"),
        ("minute", "0001-01-01 01:02:00 BC"),
        ("month", "0001-01-01 00:00:00 BC"),
        ("quarter", "0001-01-01 00:00:00 BC"),
        ("second", "0001-01-01 01:02:03 BC"),
        ("week", "0002-12-27 00:00:00 BC"),
        ("year", "0001-01-01 00:00:00 BC"),
    ]);
    date_trunc_cases(Timestamp, "0044-03-15 12:00 BC", &[
        ("century", "0100-01-01 00:00:00 BC"),
        ("day", "0044-03-15 00:00:00 BC"),
        ("decade", "0051-01-01 00:00:00 BC"),
        ("hour", "0044-03-15 12:00:00 BC"),
        ("microseconds", "0044-03-15 12:00:00 BC"),
        ("millennium", "1000-01-01 00:00:00 BC"),
        ("milliseconds", "0044-03-15 12:00:00 BC"),
        ("minute", "0044-03-15 12:00:00 BC"),
        ("month", "0044-03-01 00:00:00 BC"),
        ("quarter", "0044-01-01 00:00:00 BC"),
        ("second", "0044-03-15 12:00:00 BC"),
        ("week", "0044-03-11 00:00:00 BC"),
        ("year", "0044-01-01 00:00:00 BC"),
    ]);
    date_trunc_cases(Timestamp, "2016-01-01", &[
        ("century", "2001-01-01 00:00:00"),
        ("day", "2016-01-01 00:00:00"),
        ("decade", "2010-01-01 00:00:00"),
        ("hour", "2016-01-01 00:00:00"),
        ("microseconds", "2016-01-01 00:00:00"),
        ("millennium", "2001-01-01 00:00:00"),
        ("milliseconds", "2016-01-01 00:00:00"),
        ("minute", "2016-01-01 00:00:00"),
        ("month", "2016-01-01 00:00:00"),
        ("quarter", "2016-01-01 00:00:00"),
        ("second", "2016-01-01 00:00:00"),
        ("week", "2015-12-28 00:00:00"),
        ("year", "2016-01-01 00:00:00"),
    ]);
    date_trunc_cases(Timestamp, "infinity", &[
        ("century", "infinity"),
        ("day", "infinity"),
        ("decade", "infinity"),
        ("hour", "infinity"),
        ("microseconds", "infinity"),
        ("millennium", "infinity"),
        ("milliseconds", "infinity"),
        ("minute", "infinity"),
        ("month", "infinity"),
        ("quarter", "infinity"),
        ("second", "infinity"),
        ("week", "infinity"),
        ("year", "infinity"),
    ]);
    date_trunc_cases(Timestamptz, "2024-02-29 13:45:06.789123+00", &[
        ("century", "2001-01-01 00:00:00+00"),
        ("day", "2024-02-29 00:00:00+00"),
        ("decade", "2020-01-01 00:00:00+00"),
        ("hour", "2024-02-29 13:00:00+00"),
        ("microseconds", "2024-02-29 13:45:06.789123+00"),
        ("millennium", "2001-01-01 00:00:00+00"),
        ("milliseconds", "2024-02-29 13:45:06.789+00"),
        ("minute", "2024-02-29 13:45:00+00"),
        ("month", "2024-02-01 00:00:00+00"),
        ("quarter", "2024-01-01 00:00:00+00"),
        ("second", "2024-02-29 13:45:06+00"),
        ("week", "2024-02-26 00:00:00+00"),
        ("year", "2024-01-01 00:00:00+00"),
    ]);
    date_trunc_cases(Interval, "1 year 2 mons 3 days 04:05:06.789123", &[
        ("century", "00:00:00"),
        ("day", "1 year 2 mons 3 days"),
        ("decade", "00:00:00"),
        ("hour", "1 year 2 mons 3 days 04:00:00"),
        ("microseconds", "1 year 2 mons 3 days 04:05:06.789123"),
        ("millennium", "00:00:00"),
        ("milliseconds", "1 year 2 mons 3 days 04:05:06.789"),
        ("minute", "1 year 2 mons 3 days 04:05:00"),
        ("month", "1 year 2 mons"),
        ("quarter", "1 year"),
        ("second", "1 year 2 mons 3 days 04:05:06"),
        ("year", "1 year"),
    ]);
    date_trunc_cases(Interval, "-1 year -5 mons -3 days -04:05:06.789123", &[
        ("century", "00:00:00"),
        ("day", "-1 years -5 mons -3 days"),
        ("decade", "00:00:00"),
        ("hour", "-1 years -5 mons -3 days -04:00:00"),
        ("microseconds", "-1 years -5 mons -3 days -04:05:06.789123"),
        ("millennium", "00:00:00"),
        ("milliseconds", "-1 years -5 mons -3 days -04:05:06.789"),
        ("minute", "-1 years -5 mons -3 days -04:05:00"),
        ("month", "-1 years -5 mons"),
        ("quarter", "-1 years -3 mons"),
        ("second", "-1 years -5 mons -3 days -04:05:06"),
        ("year", "-1 years"),
    ]);
    date_trunc_cases(Interval, "-2 mons", &[
        ("century", "00:00:00"),
        ("day", "-2 mons"),
        ("decade", "00:00:00"),
        ("hour", "-2 mons"),
        ("microseconds", "-2 mons"),
        ("millennium", "00:00:00"),
        ("milliseconds", "-2 mons"),
        ("minute", "-2 mons"),
        ("month", "-2 mons"),
        ("quarter", "00:00:00"),
        ("second", "-2 mons"),
        ("year", "00:00:00"),
    ]);
    date_trunc_cases(Interval, "infinity", &[
        ("century", "infinity"),
        ("day", "infinity"),
        ("decade", "infinity"),
        ("hour", "infinity"),
        ("microseconds", "infinity"),
        ("millennium", "infinity"),
        ("milliseconds", "infinity"),
        ("minute", "infinity"),
        ("month", "infinity"),
        ("quarter", "infinity"),
        ("second", "infinity"),
        ("year", "infinity"),
    ]);
}

fn p(kind: Kind, src: &str) -> Res<Temporal> {
    session().parse(kind,src)
}

fn check(result: Res<Temporal>, state: &str, want: &str) {
    match result {
        Ok(v) => assert!(state.is_empty() && v.format(Zone::UTC) == want,
            "expected {} {}, got {}",state,want,v.format(Zone::UTC)),
        Err(e) => assert!(state == e.code && want == e.message,
            "expected {} {}, got {} {}",state,want,e.code,e.message),
    }
}

#[test]
fn input_errors() {
    let rows = [
        (Date, "0000-01-01", "22008", "date/time field value out of range: \"0000-01-01\""),
        (Date, "0000-01-01 BC", "22008", "date/time field value out of range: \"0000-01-01 BC\""),
        (Date, "2023-02-29", "22008", "date/time field value out of range: \"2023-02-29\""),
        (Date, "1900-02-29", "22008", "date/time field value out of range: \"1900-02-29\""),
        (Date, "2000-13-01", "22008", "date/time field value out of range: \"2000-13-01\""),
        (Date, "13-14-2010", "22008", "date/time field value out of range: \"13-14-2010\""),
        (Date, "2020-01-32", "22008", "date/time field value out of range: \"2020-01-32\""),
        (Date, "2024-01-00", "22008", "date/time field value out of range: \"2024-01-00\""),
        (Date, "5874898-01-01", "22008", "date out of range: \"5874898-01-01\""),
        (Date, "4714-11-23 BC", "22008", "date out of range: \"4714-11-23 BC\""),
        (Date, "J-1", "22007", "invalid input syntax for type date: \"J-1\""),
        (Date, "not a date", "22007", "invalid input syntax for type date: \"not a date\""),
        (Date, "2024-1", "22007", "invalid input syntax for type date: \"2024-1\""),
        (Date, "2024-367", "22007", "invalid input syntax for type date: \"2024-367\""),
        (Date, "", "22007", "invalid input syntax for type date: \"\""),
        (Date, "2024-01-01 25:00", "22008", "date/time field value out of range: \"2024-01-01 25:00\""),
        (Time, "epoch", "22007", "invalid input syntax for type time: \"epoch\""),
        (Time, "today", "22007", "invalid input syntax for type time: \"today\""),
        (Time, "25:00", "22008", "date/time field value out of range: \"25:00\""),
        (Time, "24:00:00.1", "22008", "date/time field value out of range: \"24:00:00.1\""),
        (Time, "12:60:00", "22008", "date/time field value out of range: \"12:60:00\""),
        (Time, "12:00:61", "22008", "date/time field value out of range: \"12:00:61\""),
        (Time, "abc", "22007", "invalid input syntax for type time: \"abc\""),
        (Time, "12 PM", "22007", "invalid input syntax for type time: \"12 PM\""),
        (Time, "23:59:60.5", "22008", "date/time field value out of range: \"23:59:60.5\""),
        (Time, "2000-01-01", "22007", "invalid input syntax for type time: \"2000-01-01\""),
        (Timestamp, "allballs", "22007", "invalid input syntax for type timestamp: \"allballs\""),
        (Timestamp, "2024-01-01T", "22007", "invalid input syntax for type timestamp: \"2024-01-01T\""),
        (Timestamp, "294277-01-01", "22008", "timestamp out of range: \"294277-01-01\""),
        (Timestamp, "2024-01-01 24:00:01", "22008", "date/time field value out of range: \"2024-01-01 24:00:01\""),
        (Timestamp, "foo", "22007", "invalid input syntax for type timestamp: \"foo\""),
        (Timestamp, "2024-01-01 12:00+16", "22009", "time zone displacement out of range: \"2024-01-01 12:00+16\""),
        (Timestamptz, "foo", "22007", "invalid input syntax for type timestamp with time zone: \"foo\""),
        (Timestamptz, "2024-01-01 10:00+16", "22009", "time zone displacement out of range: \"2024-01-01 10:00+16\""),
        (Timestamptz, "2024-02-29 12:00:00-20:30", "22009", "time zone displacement out of range: \"2024-02-29 12:00:00-20:30\""),
        (Timestamptz, "2024-01-01 10:00 Unknown/Zone", "22023", "time zone \"unknown/zone\" not recognized"),
        (Timestamptz, "294277-01-01", "22008", "timestamp out of range: \"294277-01-01\""),
        (Interval, "epoch", "22007", "invalid input syntax for type interval: \"epoch\""),
        (Interval, "2147483648 days", "22015", "interval field value out of range: \"2147483648 days\""),
        (Interval, "1-12", "22015", "interval field value out of range: \"1-12\""),
        (Interval, "1:60", "22015", "interval field value out of range: \"1:60\""),
        (Interval, "1 day 2 days", "22007", "invalid input syntax for type interval: \"1 day 2 days\""),
        (Interval, "1 2", "22007", "invalid input syntax for type interval: \"1 2\""),
        (Interval, "invalid", "22007", "invalid input syntax for type interval: \"invalid\""),
        (Interval, "9223372036854775808 microseconds", "22015", "interval field value out of range: \"9223372036854775808 microseconds\""),
    ];
    for (kind,src,state,msg) in rows {
        check(p(kind,src),state,msg);
    }
}

fn operators_cases() -> Res<()> {
    let z = Zone::UTC;
    let rows = [
        (p(Date,"2024-02-28")?.add_days(1), "", "2024-02-29"),
        (p(Date,"2023-02-28")?.add_days(1), "", "2023-03-01"),
        (p(Date,"0001-01-01")?.add_days(-1), "", "0001-12-31 BC"),
        (p(Date,"infinity")?.add_days(1), "", "infinity"),
        (p(Date,"5874897-12-31")?.add_days(1), "22008", "date out of range"),
        (p(Date,"2024-03-01")?.sub_days(1), "", "2024-02-29"),
        (p(Date,"-infinity")?.sub_days(1), "", "-infinity"),
        (p(Date,"J0")?.sub_days(1), "22008", "date out of range"),
        (p(Date,"2024-02-29")?.add(p(Time,"24:00")?,z), "", "2024-03-01 00:00:00"),
        (p(Date,"infinity")?.add(p(Time,"01:02")?,z), "", "infinity"),
        (p(Date,"J0")?.add(p(Time,"01:02")?,z), "", "4714-11-24 01:02:00 BC"),
        (p(Date,"5874897-12-31")?.add(p(Time,"00:00")?,z), "22008", "date out of range for timestamp"),
    ];
    for (result,state,msg) in rows { check(result,state,msg); }
    let rows = [
        (p(Date,"2024-01-31")?.add(p(Interval,"1 mon")?,z), "", "2024-02-29 00:00:00"),
        (p(Timestamp,"2024-01-31")?.add(p(Interval,"1 month")?,z), "", "2024-02-29 00:00:00"),
        (p(Timestamp,"2023-01-31")?.add(p(Interval,"1 mon")?,z), "", "2023-02-28 00:00:00"),
        (p(Timestamp,"2024-02-29")?.add(p(Interval,"1 year")?,z), "", "2025-02-28 00:00:00"),
        (p(Timestamp,"2024-03-31 13:15")?.sub(p(Interval,"1 mon 1 day 14 hours")?,z), "", "2024-02-27 23:15:00"),
        (p(Timestamp,"0001-01-01 BC")?.sub(p(Interval,"1 day")?,z), "", "0002-12-31 00:00:00 BC"),
        (p(Timestamp,"1999-12-31 23:59:59.999999")?.add(p(Interval,"1 us")?,z), "", "2000-01-01 00:00:00"),
        (p(Timestamp,"infinity")?.add(p(Interval,"1 month")?,z), "", "infinity"),
        (p(Timestamp,"-infinity")?.sub(p(Interval,"1 month")?,z), "", "-infinity"),
        (p(Timestamp,"infinity")?.add(p(Interval,"-infinity")?,z), "22008", "timestamp out of range"),
        (p(Timestamp,"2000-01-01")?.add(p(Interval,"infinity")?,z), "", "infinity"),
        (p(Timestamp,"294276-12-31")?.add(p(Interval,"1 day")?,z), "22008", "timestamp out of range"),
    ];
    for (result,state,msg) in rows { check(result,state,msg); }
    let rows = [
        (p(Timestamp,"J0")?.sub(p(Interval,"1 us")?,z), "22008", "timestamp out of range"),
        (p(Timestamptz,"2024-01-31 23:00-03")?.add(p(Interval,"1 mon")?,z), "", "2024-03-01 02:00:00+00"),
        (p(Timestamptz,"2024-02-29 12:00+05:30")?.sub(p(Interval,"1 year")?,z), "", "2023-02-28 06:30:00+00"),
        (p(Timestamptz,"2024-02-29 12:00+05:30")?.sub(p(Timestamptz,"2024-02-28 01:00-04")?,z), "", "1 day 01:30:00"),
        (p(Timestamp,"2024-01-01")?.sub(p(Timestamp,"2024-01-02 01:02:03.456")?,z), "", "-1 days -01:02:03.456"),
        (p(Timestamp,"2024-01-03 12:00")?.sub(p(Timestamp,"2024-01-01 09:00")?,z), "", "2 days 03:00:00"),
        (p(Timestamp,"infinity")?.sub(p(Timestamp,"infinity")?,z), "22008", "interval out of range"),
        (p(Timestamp,"infinity")?.sub(p(Timestamp,"-infinity")?,z), "", "infinity"),
        (p(Timestamp,"294276-12-31")?.sub(p(Timestamp,"J0")?,z), "22008", "interval out of range"),
        (p(Time,"23:30")?.add(p(Interval,"1 hour")?,z), "", "00:30:00"),
        (p(Time,"00:30")?.sub(p(Interval,"1 month 2 days 1 hour")?,z), "", "23:30:00"),
        (p(Time,"24:00")?.add(p(Interval,"0")?,z), "", "00:00:00"),
    ];
    for (result,state,msg) in rows { check(result,state,msg); }
    let rows = [
        (p(Time,"04:00")?.sub(p(Time,"19:00")?,z), "", "-15:00:00"),
        (p(Time,"00:00")?.add(p(Interval,"infinity")?,z), "22008", "cannot add infinite interval to time"),
        (p(Time,"01:00")?.sub(p(Interval,"-infinity")?,z), "22008", "cannot subtract infinite interval from time"),
        (p(Interval,"1 mon")?.add(p(Interval,"30 days")?,z), "", "1 mon 30 days"),
        (p(Interval,"1 year 3 days")?.sub(p(Interval,"2 mons 5 hours")?,z), "", "10 mons 3 days -05:00:00"),
        (p(Interval,"1 day")?.add(p(Interval,"-infinity")?,z), "", "-infinity"),
        (p(Interval,"infinity")?.sub(p(Interval,"infinity")?,z), "22008", "interval out of range"),
        (p(Interval,"2147483647 days")?.add(p(Interval,"1 day")?,z), "22008", "interval out of range"),
        (p(Timestamp,"2004-06-01")?.age(p(Timestamp,"2004-04-30")?,z), "", "1 mon 1 day"),
        (p(Timestamp,"2004-04-30")?.age(p(Timestamp,"2004-06-01")?,z), "", "-1 mons -1 days"),
        (p(Timestamp,"2024-03-01")?.age(p(Timestamp,"2024-01-31 23:00")?,z), "", "1 mon 01:00:00"),
        (p(Timestamp,"2024-02-29")?.age(p(Timestamp,"2023-02-28")?,z), "", "1 year 1 day"),
    ];
    for (result,state,msg) in rows { check(result,state,msg); }
    let rows = [
        (p(Timestamp,"2000-01-01")?.age(p(Timestamp,"0001-01-01 BC")?,z), "", "2000 years"),
        (p(Timestamp,"infinity")?.age(p(Timestamp,"2000-01-01")?,z), "", "infinity"),
        (p(Timestamp,"infinity")?.age(p(Timestamp,"infinity")?,z), "22008", "interval out of range"),
        (p(Interval,"1 mon 1 day")?.mul(1.5), "", "1 mon 16 days 12:00:00"),
        (p(Interval,"1 mon 1 day")?.div(3.0), "", "10 days 08:00:00"),
        (p(Interval,"1 mon")?.div(7.0), "", "4 days 06:51:25.6896"),
        (p(Interval,"1 mon 2 days")?.mul(0.1), "", "3 days 04:48:00"),
        (p(Interval,"1.5 days")?.mul(-1.5), "", "-1 days -30:00:00"),
        (p(Interval,"1 us")?.div(2.0), "", "00:00:00"),
        (p(Interval,"1 day")?.div(0.0), "22012", "division by zero"),
        (p(Interval,"infinity")?.mul(0.0), "22008", "interval out of range"),
        (p(Interval,"-infinity")?.mul(-1.0), "", "infinity"),
    ];
    for (result,state,msg) in rows { check(result,state,msg); }
    let rows = [
        (p(Interval,"1 day")?.mul(f64::INFINITY), "", "infinity"),
        (p(Interval,"1 day")?.mul(f64::NAN), "22008", "interval out of range"),
        (p(Interval,"1 mon -35 days 49 hours")?.negate(), "", "-1 mons +35 days -49:00:00"),
        (p(Interval,"-1 mon 35 days -49 hours")?.negate(), "", "1 mon -35 days +49:00:00"),
        (p(Interval,"-1 day 2 hours")?.negate(), "", "1 day -02:00:00"),
        (p(Interval,"1 mon -1 hour")?.negate(), "", "-1 mons +01:00:00"),
        (p(Interval,"infinity")?.negate(), "", "-infinity"),
        (p(Interval,"1 mon -35 days 49 hours")?.justify_days(), "", "-5 days +49:00:00"),
        (p(Interval,"-1 mon 35 days -49 hours")?.justify_days(), "", "5 days -49:00:00"),
        (p(Interval,"-1 day 2 hours")?.justify_days(), "", "-1 days +02:00:00"),
        (p(Interval,"1 mon -1 hour")?.justify_days(), "", "1 mon -01:00:00"),
        (p(Interval,"infinity")?.justify_days(), "", "infinity"),
    ];
    for (result,state,msg) in rows { check(result,state,msg); }
    let rows = [
        (p(Interval,"1 mon -35 days 49 hours")?.justify_hours(), "", "1 mon -32 days -23:00:00"),
        (p(Interval,"-1 mon 35 days -49 hours")?.justify_hours(), "", "-1 mons +32 days 23:00:00"),
        (p(Interval,"-1 day 2 hours")?.justify_hours(), "", "-22:00:00"),
        (p(Interval,"1 mon -1 hour")?.justify_hours(), "", "1 mon -01:00:00"),
        (p(Interval,"infinity")?.justify_hours(), "", "infinity"),
        (p(Interval,"1 mon -35 days 49 hours")?.justify_interval(), "", "-2 days -23:00:00"),
        (p(Interval,"-1 mon 35 days -49 hours")?.justify_interval(), "", "2 days 23:00:00"),
        (p(Interval,"-1 day 2 hours")?.justify_interval(), "", "-22:00:00"),
        (p(Interval,"1 mon -1 hour")?.justify_interval(), "", "29 days 23:00:00"),
        (p(Interval,"infinity")?.justify_interval(), "", "infinity"),
    ];
    for (result,state,msg) in rows { check(result,state,msg); }
    Ok(())
}

#[test]
fn operators() {
    assert!(operators_cases().is_ok());
}

fn at_zone(kind: Kind, zone: &str) -> Res<Temporal> {
    p(kind,"2024-01-01 01:00")?.timezone(Zone::parse(zone)?)
}

fn cast_value(kind: Kind, text: &str, target: Kind) -> Res<Temporal> {
    p(kind,text)?.cast(target,Zone::UTC)?.ok_or_else(|| range(target))
}

fn functions_and_casts_cases() -> Res<()> {
    let rows = [
        (p(Timestamp,"2024-01-01 15:45")?.date_bin(p(Interval,"1 day")?,p(Timestamp,"2023-01-01")?), "", "2024-01-01 00:00:00"),
        (p(Timestamp,"1999-12-31 23:59:59")?.date_bin(p(Interval,"15 minutes")?,p(Timestamp,"2000-01-01")?), "", "1999-12-31 23:45:00"),
        (p(Timestamp,"1999-12-31 23:45")?.date_bin(p(Interval,"15 minutes")?,p(Timestamp,"2000-01-01")?), "", "1999-12-31 23:45:00"),
        (p(Timestamp,"2024-02-29 12:45:06")?.date_bin(p(Interval,"7 seconds")?,p(Timestamp,"2024-02-29 13:15")?), "", "2024-02-29 12:45:01"),
        (p(Timestamp,"2024-01-01")?.date_bin(p(Interval,"0")?,p(Timestamp,"2000-01-01")?), "22008", "stride must be greater than zero"),
        (p(Timestamp,"2024-01-01")?.date_bin(p(Interval,"1 mon")?,p(Timestamp,"2000-01-01")?), "0A000", "timestamps cannot be binned into intervals containing months or years"),
        (p(Timestamp,"2024-01-01")?.date_bin(p(Interval,"infinity")?,p(Timestamp,"2000-01-01")?), "22008", "timestamps cannot be binned into infinite intervals"),
        (p(Timestamp,"2024-01-01")?.date_bin(p(Interval,"1 hour")?,p(Timestamp,"infinity")?), "22008", "origin out of range"),
        (p(Timestamp,"infinity")?.date_bin(p(Interval,"1 day")?,p(Timestamp,"2000-01-01")?), "", "infinity"),
        (p(Timestamp,"294276-12-31")?.date_bin(p(Interval,"1 hour")?,p(Timestamp,"J0")?), "22008", "interval out of range"),
        (make_date(2024,2,29), "", "2024-02-29"),
        (make_date(-1,1,1), "", "0001-01-01 BC"),
    ];
    for (result,state,msg) in rows { check(result,state,msg); }
    let rows = [
        (make_date(0,1,1), "22008", "date field value out of range: 0-01-01"),
        (make_date(2023,2,29), "22008", "date field value out of range: 2023-02-29"),
        (make_date(5874898,1,1), "22008", "date out of range: 5874898-01-01"),
        (make_time(1,2,3.456), "", "01:02:03.456"),
        (make_time(24,0,0.0), "", "24:00:00"),
        (make_time(25,1,1.25), "22008", "time field value out of range: 25:01:1.25"),
        (make_time(1,2,60.0), "", "01:03:00"),
        (make_timestamp(2024,2,29,1,2,3.4), "", "2024-02-29 01:02:03.4"),
        (make_timestamp(294277,1,1,0,0,0.0), "22008", "timestamp out of range: 294277-01-01 0:00:00"),
        (make_interval(1,2,3,4,5,6,7.89), "", "1 year 2 mons 25 days 05:06:07.89"),
        (make_interval(2147483647,0,0,0,0,0,0.0), "22008", "interval out of range"),
        (to_timestamp(0.0), "", "1970-01-01 00:00:00+00"),
    ];
    for (result,state,msg) in rows { check(result,state,msg); }
    let rows = [
        (to_timestamp(-0.5), "", "1969-12-31 23:59:59.5+00"),
        (to_timestamp(1700000000.123456), "", "2023-11-14 22:13:20.123456+00"),
        (to_timestamp(1e20), "22008", "timestamp out of range: \"1e+20\""),
        (make_timestamptz(2024,1,1,0,0,0.0,Zone::east(19800)?), "", "2023-12-31 18:30:00+00"),
        (make_timestamptz(2024,1,1,0,0,0.0,Zone::parse_iso("+0530")?), "", "2023-12-31 18:30:00+00"),
        (make_timestamptz(2024,1,1,0,0,0.0,Zone::parse_iso("UTC+3")?), "", "2024-01-01 03:00:00+00"),
        (p(Timestamptz,"2024-01-01+05:30"), "", "2023-12-31 18:30:00+00"),
        (p(Timestamp,"2024-02-29 allballs"), "", "2024-02-29 00:00:00"),
        (to_timestamp(f64::NAN), "22008", "timestamp cannot be NaN"),
        (to_timestamp(f64::INFINITY), "", "infinity"),
        (parse_interval("1","day"), "", "1 day"),
        (parse_interval("1.5","month"), "", "1 mon"),
        (parse_interval("1.5","year"), "", "1 year"),
        (parse_interval("02:30","minute to second"), "", "00:02:30"),
        (parse_interval("2 03:04","day to hour"), "", "2 days 03:00:00"),
        (parse_interval("1","day to second"), "", "00:00:01"),
    ];
    for (result,state,msg) in rows { check(result,state,msg); }
    let rows = [
        (parse_interval("1","hour"), "", "01:00:00"),
        (parse_interval("12","minute"), "", "00:12:00"),
        (parse_interval("1-2","year"), "", "1 year"),
        (parse_interval("1-2","month"), "", "1 year 2 mons"),
        (at_zone(Timestamp,"Z"), "", "2024-01-01 01:00:00+00"),
        (at_zone(Timestamptz,"Z"), "", "2024-01-01 01:00:00"),
        (at_zone(Timestamp,"GMT"), "", "2024-01-01 01:00:00+00"),
        (at_zone(Timestamptz,"GMT"), "", "2024-01-01 01:00:00"),
        (at_zone(Timestamp,"UTC"), "", "2024-01-01 01:00:00+00"),
        (at_zone(Timestamptz,"UTC"), "", "2024-01-01 01:00:00"),
        (at_zone(Timestamp,"UTC+3"), "", "2024-01-01 04:00:00+00"),
        (at_zone(Timestamptz,"UTC+3"), "", "2023-12-31 22:00:00"),
    ];
    for (result,state,msg) in rows { check(result,state,msg); }
    let rows = [
        (at_zone(Timestamp,"+05:30"), "", "2024-01-01 06:30:00+00"),
        (at_zone(Timestamptz,"+05:30"), "", "2023-12-31 19:30:00"),
        (at_zone(Timestamp,"-03:30"), "", "2023-12-31 21:30:00+00"),
        (at_zone(Timestamptz,"-03:30"), "", "2024-01-01 04:30:00"),
        (at_zone(Timestamp,"Unknown/Zone"), "22023", "time zone \"Unknown/Zone\" not recognized"),
        (at_zone(Timestamptz,"Unknown/Zone"), "22023", "time zone \"Unknown/Zone\" not recognized"),
        (cast_value(Date,"2024-01-01",Timestamp), "", "2024-01-01 00:00:00"),
        (cast_value(Date,"infinity",Timestamp), "", "infinity"),
        (cast_value(Date,"5874897-12-31",Timestamp), "22008", "date out of range for timestamp"),
        (cast_value(Date,"2024-01-01",Timestamptz), "", "2024-01-01 00:00:00+00"),
        (cast_value(Time,"24:00",Interval), "", "24:00:00"),
        (cast_value(Timestamp,"2024-01-01 01:00",Timestamptz), "", "2024-01-01 01:00:00+00"),
    ];
    for (result,state,msg) in rows { check(result,state,msg); }
    let rows = [
        (cast_value(Timestamp,"2024-01-01 01:00",Date), "", "2024-01-01"),
        (cast_value(Timestamp,"infinity",Date), "", "infinity"),
        (cast_value(Timestamp,"2024-01-01 01:00",Time), "", "01:00:00"),
        (cast_value(Timestamptz,"2024-01-01 01:00+05",Date), "", "2023-12-31"),
        (cast_value(Timestamptz,"2024-01-01 01:00+05",Time), "", "20:00:00"),
        (cast_value(Timestamptz,"2024-01-01 01:00+05",Timestamp), "", "2023-12-31 20:00:00"),
        (cast_value(Interval,"-1 day -1 hour",Time), "", "23:00:00"),
        (cast_value(Interval,"infinity",Time), "22008", "cannot convert infinite interval to time"),
    ];
    for (result,state,msg) in rows { check(result,state,msg); }
    Ok(())
}

#[test]
fn functions_and_casts() {
    assert!(functions_and_casts_cases().is_ok());
}

// SET TIME ZONE '+05:30'. The same transaction returned the microsecond
// clock below from (extract(epoch from now())-946684800)*1000000.
fn snapshot_cases() -> Res<()> {
    let z = Zone::parse("+05:30")?;
    let s = Session::new(z,851074419094032)?;
    for (kind,word,want) in [
        (Date, "now", "2026-12-20"),
        (Time, "now", "04:03:39.094032"),
        (Timestamp, "now", "2026-12-20 04:03:39.094032"),
        (Timestamptz, "now", "2026-12-20 04:03:39.094032-05:30"),
        (Timestamptz, "today", "2026-12-20 00:00:00-05:30"),
        (Timestamp, "tomorrow", "2026-12-21 00:00:00"),
        (Date, "yesterday", "2026-12-19"),
        (Timestamptz, "epoch", "1969-12-31 18:30:00-05:30"),
        (Timestamp, "epoch", "1970-01-01 00:00:00"),
    ] {
        assert!(s.parse(kind,word)?.format(z) == want);
    }
    let a = s.age(s.parse(Timestamp,"2024-02-29 12:00")?)?;
    let b = s.age(s.parse(Timestamptz,"2024-02-29 12:00+00")?)?;
    assert!(a.format(z) == "2 years 9 mons 19 days 12:00:00");
    assert!(b.format(z) == "2 years 9 mons 19 days 17:30:00");
    let v = s.parse(Timestamptz,"2024-02-01 03:00+00")?;
    assert!(v.format(z) == "2024-01-31 21:30:00-05:30");
    for (kind,want) in [(Date,"2024-01-31"),(Time,"21:30:00"),(Timestamp,"2024-01-31 21:30:00")] {
        assert!(v.cast(kind,z)?.map(|x| x.format(z)).as_deref() == Some(want));
    }
    for (name,n) in [("timezone",-19800),("timezone_hour",-5),("timezone_minute",-30)] {
        assert!(v.extract(name,z)? == Some((n.to_string(),0)));
        assert!(v.date_part(name,z)? == Some(n as f64));
    }
    assert!(v.date_trunc("day",z)?.format(z) == "2024-01-31 00:00:00-05:30");
    assert!(v.add(p(Interval,"1 mon")?,z)?.format(z) == "2024-02-29 21:30:00-05:30");
    Ok(())
}

#[test]
fn transaction_clock() {
    assert!(snapshot_cases().is_ok());
}

fn order_cases() -> Res<()> {
    for (kind,a,b) in [
        (Date,"J0","2000-01-01"),
        (Time,"00:00","24:00"),
        (Timestamp,"2000-01-01","infinity"),
        (Timestamptz,"2000-01-01 00:00+05","2000-01-01"),
        (Interval,"29 days","30 days"),
    ] {
        let x = p(kind,a)?;
        let y = p(kind,b)?;
        assert!(x < y && x.key() < y.key());
    }
    let a = p(Interval,"1 month")?;
    let b = p(Interval,"30 days")?;
    assert!(a == b && a.key() == b.key());
    let mut keys = std::collections::HashMap::new();
    keys.insert(a,1);
    assert!(keys.get(&b) == Some(&1));
    assert!(p(Date,"J0")?.isfinite());
    assert!(!p(Interval,"infinity")?.isfinite());
    let inf = p(Timestamp,"infinity")?;
    assert!(!inf.isfinite());
    assert!(inf.cast(Time,Zone::UTC)?.is_none());
    assert!(p(Date,"2024-03-01")?.days_since(p(Date,"2024-02-28")?)? == 2);
    assert!(p(Date,"5874897-12-31")?.days_since(p(Date,"J0")?)? == 2147483493);
    let fail = p(Date,"infinity")?.days_since(p(Date,"2000-01-01")?);
    assert!(fail.err().map(|e| (e.code,e.message)) == Some(("22008","cannot subtract infinite dates".to_string())));
    Ok(())
}

#[test]
fn ordering_and_scalar_results() {
    assert!(order_cases().is_ok());
}

#[test]
fn format_templates() {
    let rows = [
        (Timestamp, "2024-02-29 13:45:06.789123", "YYYY-MM-DD\"T\"HH24:MI:SS.US", "", "2024-02-29T13:45:06.789123"),
        (Timestamp, "1999-12-31 23:59:59.999999", "YYYYMMDD HH24MISS MS US", "", "19991231 235959 999 999999"),
        (Timestamp, "0001-01-01 BC", "YYYY MM DD BC Day Mon Month Dy", "", "0001 01 01 BC Saturday  Jan January   Sat"),
        (Date, "2024-02-29", "YYYY-MM-DD TZ", "", "2024-02-29 UTC"),
        (Timestamptz, "2024-09-04 01:02:03.004005+00", "YYYY MM DD HH24 MI SS MS US Mon Month Dy Day AM/PM TZ", "", "2024 09 04 01 02 03 004 004005 Sep September Wed Wednesday AM/AM UTC"),
        (Timestamptz, "2024-01-01 18:25:00+05", "dy, DD MONTH YYYY HH12:MI pm tz", "", "mon, 01 JANUARY   2024 01:25 pm utc"),
        (Time, "13:45", "HH24:MI:SS", "", "13:45:00"),
        (Interval, "1 year 3 months 1 day 25 hours", "YYYY MM DD HH24 MI SS MS US", "", "0001 03 01 25 00 00 000 000000"),
        (Timestamp, "2024-05-01", "day mon DY MON Day Month FMDay FMMonth", "", "wednesday may WED MAY Wednesday May       Wednesday May"),
        (Timestamp, "2024-04-04", "HH12:MI:SS AM", "", "12:00:00 AM"),
        (Timestamp, "infinity", "YYYY", "", ""),
        (Interval, "1 day", "Day", "22007", "invalid format specification for an interval value"),
    ];
    for (kind,s,f,code,want) in rows {
        match p(kind,s).and_then(|v| v.to_char(f,Zone::UTC)) {
            Ok(out) => assert!(code.is_empty() && out.as_deref() == if want.is_empty() { None } else { Some(want) },
                "{} expected {}, got {:?}",f,want,out),
            Err(e) => assert!(e.code == code && e.message == want),
        }
    }
}

#[test]
fn input_templates() {
    let rows = [
        (Date, "2024-02-29", "YYYY-MM-DD", "", "2024-02-29"),
        (Date, "20240229", "YYYYMMDD", "", "2024-02-29"),
        (Date, "01 Feb 2024", "DD Mon YYYY", "", "2024-02-01"),
        (Date, "January 08, 1999", "Month DD, YYYY", "", "1999-01-08"),
        (Date, "15 Mar 0044 BC", "DD Mon YYYY BC", "", "0044-03-15 BC"),
        (Date, "2024-03", "YYYY-MM", "", "2024-03-01"),
        (Date, "2024-02-30", "YYYY-MM-DD", "22008", "date/time field value out of range: \"2024-02-30\""),
        (Date, "2024-13-01", "YYYY-MM-DD", "22008", "date/time field value out of range: \"2024-13-01\""),
        (Date, "bad", "YYYY-MM-DD", "22007", "invalid value \"bad\" for \"YYYY\""),
        (Date, "Thu, 29 Feb 2024", "Dy, DD Mon YYYY", "", "2024-02-29"),
        (Date, "2024", "YYYY", "", "2024-01-01"),
        (Date, "12/31/1999", "MM/DD/YYYY", "", "1999-12-31"),
        (Timestamptz, "2024-01-01 13:45:06 UTC", "YYYY-MM-DD HH24:MI:SS TZ", "", "2024-01-01 13:45:06+00"),
        (Timestamptz, "2024-02-29 12:34:56.1234", "YYYY-MM-DD HH24:MI:SS.US", "", "2024-02-29 12:34:56.1234+00"),
        (Timestamptz, "2024-02-29 12:34:56.789", "YYYY-MM-DD HH24:MI:SS.MS", "", "2024-02-29 12:34:56.789+00"),
        (Timestamptz, "2024-02-29T13:45:00", "YYYY-MM-DD\"T\"HH24:MI:SS", "", "2024-02-29 13:45:00+00"),
        (Timestamptz, "2024-01-01 01:00 +05:30", "YYYY-MM-DD HH24:MI TZ", "", "2023-12-31 19:30:00+00"),
        (Timestamptz, "2024-01-01 01:00 ABC", "YYYY-MM-DD HH24:MI TZ", "22007", "invalid value \"ABC\" for \"TZ\""),
        (Timestamptz, "2024/01/01 13:15PM", "YYYY/MM/DD HH12:MIAM", "22007", "hour \"13\" is invalid for the 12-hour clock"),
        (Timestamptz, "2024-02-29 24:00", "YYYY-MM-DD HH24:MI", "22008", "date/time field value out of range: \"2024-02-29 24:00\""),
        (Timestamptz, "01:02:03", "HH24:MI:SS", "", "0001-01-01 01:02:03+00 BC"),
        (Timestamptz, "2024-03-04 01:05 pm", "YYYY-MM-DD HH12:MI am", "", "2024-03-04 13:05:00+00"),
        (Timestamptz, "2024-01-01 12:30 AM", "YYYY-MM-DD HH12:MI AM", "", "2024-01-01 00:30:00+00"),
        (Timestamptz, "20240101123456", "YYYYMMDDHH24MISS", "", "2024-01-01 12:34:56+00"),
    ];
    for (kind,s,f,code,want) in rows {
        let v = if kind == Date { to_date(s,f) } else { session().to_timestamp(s,f) };
        check(v,code,want);
    }
}

#[test]
fn field_errors() {
    for (kind,input,field,state,msg) in [
        (Time,"01:00","year","0A000","unit \"year\" not supported for type time without time zone"),
        (Date,"2024-01-01","hour","0A000","unit \"hour\" not supported for type date"),
        (Timestamp,"2000-01-01","timezone","0A000","unit \"timezone\" not supported for type timestamp without time zone"),
        (Interval,"1 day","dow","0A000","unit \"dow\" not supported for type interval"),
        (Time,"00:00","blah","22023","unit \"blah\" not recognized for type time without time zone"),
    ] {
        let got = p(kind,input).and_then(|v| v.extract(field,Zone::UTC));
        assert!(got.err().map(|e| (e.code,e.message)) == Some((state,msg.to_string())));
    }
    for (kind,input,field,state,msg) in [
        (Interval,"1 month","week","0A000","unit \"week\" not supported for type interval"),
        (Timestamp,"2024-01-01","dow","22023","unit \"dow\" not recognized for type timestamp without time zone"),
        (Timestamp,"2024-01-01","howdy","22023","unit \"howdy\" not recognized for type timestamp without time zone"),
    ] {
        check(p(kind,input).and_then(|v| v.date_trunc(field,Zone::UTC)),state,msg);
    }
}

#[test]
fn punctuation_ends_a_field() {
    for (kind,input,want) in [
        (Date,"'2012-01-02'","2012-01-02"), (Date,"[(2012-01-02)];","2012-01-02"), (Date,"2012_01_02","2012-01-02"),
        (Date,"/2012-01-02:","2012-01-02"), (Date,"'January' 2, 2012","2012-01-02"), (Time,"?10:00?","10:00:00"),
        (Timestamp,"2012-01-02 @ '10:00'","2012-01-02 10:00:00"), (Interval,"'1 day'; 2 hours","1 day 02:00:00"),
        (Interval,"1:00 'ago'","-01:00:00"),
    ] { check(p(kind,input),"",want); }
    for (kind,input) in [(Date,"#"), (Date,"'"), (Date,"2012'-01-02"), (Date,"2012-01-02 -"), (Date,"2012-01-02."), (Date,".2012-01-02"),
        (Interval,"'P1D'"), (Interval,"a'b")] {
        assert!(p(kind,input).err().map(|e| e.code) == Some("22007"));
    }
}
