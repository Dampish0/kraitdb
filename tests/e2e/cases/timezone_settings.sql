-- setup
DROP TABLE IF EXISTS m_zone;

SET TIME ZONE 'UTC';
CREATE TABLE m_zone(z timestamptz);
INSERT INTO m_zone VALUES ('2024-01-01 02:00:00+02'),('2024-02-01');
SET TIME ZONE 'UTC+03';
SHOW TimeZone;
UPDATE m_zone SET z=z+interval '1 hour';
SELECT z,z AT TIME ZONE 'UTC',z::date FROM m_zone ORDER BY m_zone.z;
RESET TimeZone;
SHOW TimeZone;
SET TimeZone='Bad/Zone';
DROP TABLE m_zone;
