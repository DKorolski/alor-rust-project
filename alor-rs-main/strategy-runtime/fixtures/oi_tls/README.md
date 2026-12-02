# Synthetic TLS Fixture

`test_root.crt` is a generated public test certificate, not a production trust
anchor. No signing key is retained. Production OI requires a separately reviewed
CA from an authenticated official distribution and an explicit file SHA-256.

Regeneration (OpenSSL 3; this deliberately discards the generated private key):

```sh
openssl req -x509 -newkey rsa:2048 -nodes -keyout /dev/null \
  -out test_root.crt -days 3650 -subj '/CN=OI synthetic test root' \
  -addext 'basicConstraints=critical,CA:TRUE'
```
