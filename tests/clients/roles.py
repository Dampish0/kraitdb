"""Compare libpq SCRAM logins against two disposable clusters.

The reference container must use SCRAM for TCP users other than rattledb.
rattleDB needs the equivalent HBA. Use the commands in docs/roles.md.
"""
import os
import subprocess
from psql.run import docker

REF = ["docker", "exec", "-i", "-e", "PGHOST=127.0.0.1",
       "-e", "PGPASSWORD=sample", os.environ["RATTLEDB_REF_NAME"]]
RATTLED = docker(os.environ["RATTLEDB_PORT"])
RATTLED[-1:-1] = ["-e", "PGPASSWORD=sample"]


def check(client):
    def psql(user, password="sample"):
        flags = list(client)
        flags[flags.index("PGPASSWORD=sample")] = "PGPASSWORD=" + password
        return flags + ["psql", "-XAtqw", "-U", user, "-d", "rattledb", "-v", "ON_ERROR_STOP=1"]

    def sql(statement, user="rattledb", password="sample", failure=None):
        result = subprocess.run(psql(user, password), input=statement + "\n", text=True,
                                capture_output=True, timeout=30)
        if failure is None:
            assert not result.returncode, result.stderr
            return result.stdout.strip()
        assert result.returncode and failure in result.stderr, result.stderr
        return False

    sql("""CREATE ROLE login_team;
        CREATE USER login_ok PASSWORD 'sample' CONNECTION LIMIT 1;
        GRANT login_team TO login_ok;
        ALTER ROLE login_ok SET search_path = pg_catalog;
        CREATE ROLE login_denied NOLOGIN PASSWORD 'sample';
        CREATE USER login_expired PASSWORD 'sample' VALID UNTIL '2000-01-01';
        CREATE USER login_rotate PASSWORD 'before';""")
    try:
        assert sql("select current_user; show search_path;", "login_ok") == "login_ok\npg_catalog"
        password_error = "password authentication failed"
        sql("select 1;", "login_ok", "wrong", password_error)
        sql("select 1;", "login_denied", failure="is not permitted to log in")
        for user in ["login_expired", "login_absent"]:
            sql("select 1;", user, failure=password_error)
        held = subprocess.Popen(psql("login_ok"), stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        try:
            held.stdin.write("select 1;\n")
            held.stdin.flush()
            assert held.stdout.readline().strip() == "1"
            sql("select 1;", "login_ok", failure="too many connections for role")
        finally:
            held.stdin.close()
            held.wait(30)
        sql("\\password login_rotate\nsample\nsample")
        assert sql("select current_user;", "login_rotate") == "login_rotate"
        print(client[1], "7 login checks passed")
    finally:
        sql("DROP ROLE login_ok,login_team,login_denied,login_expired,login_rotate;")


if __name__ == "__main__":
    check(REF)
    check(RATTLED)
