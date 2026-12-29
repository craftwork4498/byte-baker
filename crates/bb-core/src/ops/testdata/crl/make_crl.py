# Makes crl.pem: a CRL from a throwaway P-256 CA (the key isn't kept), with a
# CRL number, an authority key ID and three revoked certificates (one with no
# reason, one keyCompromise, one superseded with an invalidity date).
# Usage: python3 make_crl.py   (pip install cryptography)
import datetime
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import NameOID
key = ec.generate_private_key(ec.SECP256R1())
issuer = x509.Name([x509.NameAttribute(NameOID.COUNTRY_NAME, 'GB'), x509.NameAttribute(NameOID.ORGANIZATION_NAME, 'Byte Baker Test'), x509.NameAttribute(NameOID.COMMON_NAME, 'Test CRL CA')])
t = datetime.datetime(2026, 12, 1, 9, 30, tzinfo=datetime.timezone.utc)
def revoked(serial, when, ext=None):
    b = x509.RevokedCertificateBuilder().serial_number(serial).revocation_date(when)
    for e in ext or []:
        b = b.add_extension(e, critical=False)
    return b.build()
crl = (x509.CertificateRevocationListBuilder().issuer_name(issuer).last_update(t).next_update(t + datetime.timedelta(days=7))
    .add_extension(x509.CRLNumber(42), critical=False)
    .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(key.public_key()), critical=False)
    .add_revoked_certificate(revoked(0x1001, t - datetime.timedelta(days=3)))
    .add_revoked_certificate(revoked(0x1afda59567c34f68208b46432db92a7b642352d5, t - datetime.timedelta(days=2), [x509.CRLReason(x509.ReasonFlags.key_compromise)]))
    .add_revoked_certificate(revoked(7, t - datetime.timedelta(days=1), [x509.CRLReason(x509.ReasonFlags.superseded), x509.InvalidityDate(datetime.datetime(2026, 11, 20, 0, 0))]))
    .sign(key, hashes.SHA256()))
open('crl.pem', 'wb').write(crl.public_bytes(serialization.Encoding.PEM))
