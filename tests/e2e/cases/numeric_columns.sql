-- setup
DROP TABLE IF EXISTS m_num;

CREATE TABLE m_num(n numeric(6,2), x numeric);
INSERT INTO m_num VALUES (1.235,123456789012345678901234567890123456789.12345),(-2,'Infinity'),(3,'NaN');
UPDATE m_num SET n=n+0.125 WHERE n<0;
SELECT n,x,x+1 FROM m_num ORDER BY x;
SELECT sum(n),avg(n),stddev(n),variance(n),var_pop(n),stddev_pop(n) FROM m_num;
SELECT round(2.555,2),trunc(-3.456,1),sqrt(4.0),power(2.0,4),2.0^3,exp(1.0),ln(2.0),log(2,8);
SELECT mod(8.5,2),div(8.5,2),gcd(12.0,4),lcm(6,4),factorial(40),scale(2.300),trim_scale(2.300),width_bucket(4,0,10,5);
SELECT 127::numeric(4,-1), '-Infinity'::numeric;
INSERT INTO m_num VALUES (10000,0);
UPDATE m_num SET n=10000;
DROP TABLE m_num;
