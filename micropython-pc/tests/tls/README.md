Test-only certificates for `tests/cli.rs`'s TLS server (never trust them
anywhere else; the key is public): a CA (`ca.der`, and as PEM `ca.pem`), and `server.der` for
`localhost` and `127.0.0.1` signed by it, with its key (`server.key.der`,
PKCS#8). Valid for 100 years from 2026-12-09. Made with OpenSSL 1.1.1 (its
`req -addext` would repeat the CA's basicConstraints, which webpki refuses):

    openssl ecparam -name prime256v1 -genkey -noout -out ca.key
    openssl req -new -key ca.key -subj "/CN=micropython-rs test CA" -out ca.csr
    # caext.cnf: basicConstraints=critical,CA:TRUE
    #            keyUsage=critical,keyCertSign,cRLSign  subjectKeyIdentifier=hash
    openssl x509 -req -in ca.csr -signkey ca.key -days 36500 -extfile caext.cnf -out ca.pem
    openssl ecparam -name prime256v1 -genkey -noout -out server.key
    openssl req -new -key server.key -subj "/CN=localhost" -out server.csr
    # ext.cnf: basicConstraints=critical,CA:FALSE  keyUsage=critical,digitalSignature
    #          extendedKeyUsage=serverAuth  subjectAltName=DNS:localhost,IP:127.0.0.1
    #          authorityKeyIdentifier=keyid
    openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial \
      -days 36500 -extfile ext.cnf -out server.pem
    openssl x509 -in ca.pem -outform DER -out ca.der
    openssl x509 -in server.pem -outform DER -out server.der
    openssl pkcs8 -topk8 -nocrypt -in server.key -outform DER -out server.key.der

The CA's key isn't kept.
