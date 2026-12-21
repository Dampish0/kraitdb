#!/bin/bash
# Test keys only. Keep the CA, certificates and secrets in the test sandbox.
set -eu
cd "${TEST_TMPDIR:?}"
umask 077
for type in ED25519 P256; do
    mkdir -p "$type"
    (
        cd "$type"
        args=(-algorithm ED25519)
        if [[ $type == P256 ]]; then args=(-algorithm EC -pkeyopt ec_paramgen_curve:prime256v1); fi
        openssl genpkey "${args[@]}" -out ca.key
        openssl req -x509 -new -key ca.key -days 3 -subj '/CN=rattleDB test CA' -out ca.pem \
            -addext 'basicConstraints=critical,CA:TRUE,pathlen:0' -addext 'keyUsage=critical,keyCertSign'
        openssl genpkey "${args[@]}" -out server.key
        openssl req -new -key server.key -subj /CN=localhost -out request
        printf '%s\n' 'basicConstraints=critical,CA:FALSE' 'keyUsage=critical,digitalSignature' \
            'extendedKeyUsage=serverAuth' 'subjectAltName=DNS:localhost,DNS:host.docker.internal,IP:127.0.0.1,IP:::1' > ext
        for days in 0 2; do
            openssl x509 -req -in request -CA ca.pem -CAkey ca.key -set_serial "$((days+1))" \
                -days "$days" -extfile ext -out "leaf$days.pem"
        done
        cat leaf2.pem ca.pem > chain.pem
    )
done

# Test-only unsupported anchor first. A valid P-256 chain must still verify.
mkdir -p RSA mixed
openssl req -x509 -newkey rsa:2048 -nodes -days 3 -subj '/CN=Unsupported test CA' \
    -addext 'basicConstraints=critical,CA:TRUE' -keyout RSA/ca.key -out RSA/ca.pem
cat RSA/ca.pem P256/ca.pem > mixed/ca.pem
