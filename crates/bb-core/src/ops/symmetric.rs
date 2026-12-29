//! Symmetric ciphers: AES, ChaCha20-Poly1305, DES and Triple DES, Blowfish and SM4.

use super::keys::{KEY_FORMATS, key_bytes};
use super::prelude::*;

const AES_ARGS: &[ArgSpec] = &[
    ArgSpec::text_req("key", "Key: 16, 24 or 32 bytes"),
    ArgSpec::choice("key_format", KEY_FORMATS, "hex", "How the key is written"),
    ArgSpec::choice("mode", &["CBC", "ECB", "CTR", "GCM", "CFB", "OFB"], "CBC", "Block cipher mode"),
    ArgSpec::text("iv", "", "IV / nonce: 16 bytes (CBC, CTR, CFB, OFB), 12 (GCM), none for ECB"),
    ArgSpec::choice("iv_format", KEY_FORMATS, "hex", "How the IV is written"),
    ArgSpec::choice("padding", &["pkcs7", "none"], "pkcs7", "Padding for CBC and ECB"),
    ArgSpec::text("aad", "", "Additional authenticated data for GCM"),
    ArgSpec::choice("aad_format", KEY_FORMATS, "text", "How the aad is written"),
];

const CHACHA_ARGS: &[ArgSpec] = &[
    ArgSpec::text_req("key", "Key: 32 bytes"),
    ArgSpec::choice("key_format", KEY_FORMATS, "hex", "How the key is written"),
    ArgSpec::text_req("nonce", "Nonce: 12 bytes, or 24 for XChaCha20-Poly1305"),
    ArgSpec::choice("nonce_format", KEY_FORMATS, "hex", "How the nonce is written"),
    ArgSpec::text("aad", "", "Additional authenticated data"),
    ArgSpec::choice("aad_format", KEY_FORMATS, "text", "How the aad is written"),
];

const DES_ARGS: &[ArgSpec] = &[
    ArgSpec::text_req("key", "Key: 8 bytes (DES), 16 or 24 (Triple DES)"),
    ArgSpec::choice("key_format", KEY_FORMATS, "hex", "How the key is written"),
    ArgSpec::choice("mode", &["CBC", "ECB"], "CBC", "Block cipher mode"),
    ArgSpec::text("iv", "", "IV: 8 bytes for CBC"),
    ArgSpec::choice("iv_format", KEY_FORMATS, "hex", "How the IV is written"),
    ArgSpec::choice("padding", &["pkcs7", "none"], "pkcs7", "Padding"),
];

const BLOWFISH_ARGS: &[ArgSpec] = &[
    ArgSpec::text_req("key", "Key: 4 to 56 bytes"),
    ArgSpec::choice("key_format", KEY_FORMATS, "hex", "How the key is written"),
    ArgSpec::choice("mode", &["CBC", "ECB", "CTR", "CFB", "OFB"], "CBC", "Block cipher mode"),
    ArgSpec::text("iv", "", "IV: 8 bytes, none for ECB"),
    ArgSpec::choice("iv_format", KEY_FORMATS, "hex", "How the IV is written"),
    ArgSpec::choice("padding", &["pkcs7", "none"], "pkcs7", "Padding for CBC and ECB"),
];

const SM4_ARGS: &[ArgSpec] = &[
    ArgSpec::text_req("key", "Key: 16 bytes"),
    ArgSpec::choice("key_format", KEY_FORMATS, "hex", "How the key is written"),
    ArgSpec::choice("mode", &["CBC", "ECB", "CTR", "CFB", "OFB"], "CBC", "Block cipher mode"),
    ArgSpec::text("iv", "", "IV: 16 bytes, none for ECB"),
    ArgSpec::choice("iv_format", KEY_FORMATS, "hex", "How the IV is written"),
    ArgSpec::choice("padding", &["pkcs7", "none"], "pkcs7", "Padding for CBC and ECB"),
];

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "aes_encrypt",
        category: Category::Crypto,
        description: "Encrypt with AES (128, 192 or 256 bits, from the key length). CBC and ECB pad with PKCS#7 \
                      unless padding=none; CTR uses the IV as a 128-bit big-endian counter; CFB (full-block, OpenSSL's \
                      CFB128) and OFB take any length; GCM takes a 12-byte IV \
                      and appends the 16-byte tag to the ciphertext (as OpenSSL, Go and WebCrypto do).",
        args: AES_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| aes(v, a, true)),
    },
    OpDef {
        name: "aes_decrypt",
        category: Category::Crypto,
        description: "Decrypt AES (see aes_encrypt). For GCM the input is ciphertext then the 16-byte tag, \
                      and decryption fails if the tag doesn't match.",
        args: AES_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| aes(v, a, false)),
    },
    OpDef {
        name: "chacha20_poly1305_encrypt",
        category: Category::Crypto,
        description: "Encrypt with ChaCha20-Poly1305 (RFC 8439): a 32-byte key and a 12-byte nonce, or a 24-byte \
                      nonce for XChaCha20-Poly1305. The 16-byte tag is appended to the ciphertext.",
        args: CHACHA_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| chacha(v, a, true)),
    },
    OpDef {
        name: "chacha20_poly1305_decrypt",
        category: Category::Crypto,
        description: "Decrypt ChaCha20-Poly1305 or XChaCha20-Poly1305 (see chacha20_poly1305_encrypt): the input is the \
                      ciphertext then the 16-byte tag, and decryption fails if the tag doesn't match.",
        args: CHACHA_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| chacha(v, a, false)),
    },
    OpDef {
        name: "des_encrypt",
        category: Category::Crypto,
        description: "Encrypt with DES (8-byte key) or Triple DES (16- or 24-byte key, EDE). \
                      CBC and ECB, padded with PKCS#7 unless padding=none. DES is broken; use it only for old data.",
        args: DES_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| des(v, a, true)),
    },
    OpDef {
        name: "des_decrypt",
        category: Category::Crypto,
        description: "Decrypt DES or Triple DES (see des_encrypt).",
        args: DES_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| des(v, a, false)),
    },
    OpDef {
        name: "blowfish_encrypt",
        category: Category::Crypto,
        description: "Encrypt with Blowfish (64-bit blocks, a 4- to 56-byte key; OpenSSL's bf-* ciphers use 16 bytes). \
                      CBC and ECB pad with PKCS#7 unless padding=none; CTR uses the 8-byte IV as a big-endian counter; \
                      CFB (full-block, OpenSSL's bf-cfb) and OFB take any length. Blowfish's small block makes it \
                      unsafe for large amounts of data under one key; use it only for old data.",
        args: BLOWFISH_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| blowfish(v, a, true)),
    },
    OpDef {
        name: "blowfish_decrypt",
        category: Category::Crypto,
        description: "Decrypt Blowfish (see blowfish_encrypt).",
        args: BLOWFISH_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| blowfish(v, a, false)),
    },
    OpDef {
        name: "sm4_encrypt",
        category: Category::Crypto,
        description: "Encrypt with SM4 (GB/T 32907, the Chinese national block cipher: 128-bit blocks and a \
                      16-byte key). CBC and ECB pad with PKCS#7 unless padding=none; CTR uses the 16-byte IV as a \
                      big-endian counter; CFB (full-block, OpenSSL's sm4-cfb) and OFB take any length.",
        args: SM4_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| sm4(v, a, true)),
    },
    OpDef {
        name: "sm4_decrypt",
        category: Category::Crypto,
        description: "Decrypt SM4 (see sm4_encrypt).",
        args: SM4_ARGS,
        input: Kind::Bytes,
        output: Kind::Bytes,
        run: Runner::Sync(|v, a| sm4(v, a, false)),
    },
];

fn check_len(what: &str, got: usize, want: &[usize], cipher: &str) -> Result<()> {
    if want.contains(&got) {
        return Ok(());
    }
    let list = want.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
    Err(Error::Arg(format!("{cipher} needs a {list}-byte {what}, got {got} bytes")))
}

/// CBC or ECB with a concrete block cipher.
macro_rules! block_mode {
    ($c:ty, $mode:expr, $enc:expr, $key:expr, $iv:expr, $data:expr, $pad:expr) => {{
        use cipher::block_padding::{NoPadding, Pkcs7};
        use cipher::common::InnerInit;
        use cipher::{BlockModeDecrypt, BlockModeEncrypt, InnerIvInit, KeyInit};
        let inner = || <$c as KeyInit>::new_from_slice($key).expect("lengths checked");
        let bad_pad = || Error::op("decryption failed: bad padding (wrong key or IV, or try padding=none)");
        match ($mode, $enc, $pad) {
            ("CBC", true, true) => cbc::Encryptor::<$c>::inner_iv_slice_init(inner(), $iv)
                .expect("lengths checked")
                .encrypt_padded_vec::<Pkcs7>($data),
            ("CBC", true, false) => cbc::Encryptor::<$c>::inner_iv_slice_init(inner(), $iv)
                .expect("lengths checked")
                .encrypt_padded_vec::<NoPadding>($data),
            ("CBC", false, true) => cbc::Decryptor::<$c>::inner_iv_slice_init(inner(), $iv)
                .expect("lengths checked")
                .decrypt_padded_vec::<Pkcs7>($data)
                .map_err(|_| bad_pad())?,
            ("CBC", false, false) => cbc::Decryptor::<$c>::inner_iv_slice_init(inner(), $iv)
                .expect("lengths checked")
                .decrypt_padded_vec::<NoPadding>($data)
                .map_err(|_| bad_pad())?,
            (_, true, true) => ecb::Encryptor::<$c>::inner_init(inner()).encrypt_padded_vec::<Pkcs7>($data),
            (_, true, false) => ecb::Encryptor::<$c>::inner_init(inner()).encrypt_padded_vec::<NoPadding>($data),
            (_, false, true) => {
                ecb::Decryptor::<$c>::inner_init(inner()).decrypt_padded_vec::<Pkcs7>($data).map_err(|_| bad_pad())?
            }
            (_, false, false) => ecb::Decryptor::<$c>::inner_init(inner())
                .decrypt_padded_vec::<NoPadding>($data)
                .map_err(|_| bad_pad())?,
        }
    }};
}

/// CBC, ECB, CTR, CFB (full-block) or OFB with a concrete block cipher. `$ctr`
/// is the `ctr` flavour for its block size (a big-endian counter over the
/// whole block). Lengths must already be checked (`check_block_args`).
macro_rules! any_mode {
    ($c:ty, $ctr:ident, $mode:expr, $enc:expr, $key:expr, $iv:expr, $data:expr, $pad:expr) => {{
        use cipher::{InnerIvInit, KeyInit, StreamCipher};
        let inner = || <$c as KeyInit>::new_from_slice($key).expect("lengths checked");
        let mut buf: Vec<u8> = $data;
        match $mode {
            "CTR" => {
                let core =
                    ctr::CtrCore::<$c, ctr::flavors::$ctr>::inner_iv_slice_init(inner(), $iv).expect("lengths checked");
                cipher::StreamCipherCoreWrapper::from_core(core).apply_keystream(&mut buf);
                buf
            }
            "OFB" => {
                let core = ofb::OfbCore::<$c>::inner_iv_slice_init(inner(), $iv).expect("lengths checked");
                cipher::StreamCipherCoreWrapper::from_core(core).apply_keystream(&mut buf);
                buf
            }
            "CFB" if $enc => {
                cfb_mode::Encryptor::<$c>::inner_iv_slice_init(inner(), $iv)
                    .expect("lengths checked")
                    .encrypt(&mut buf);
                buf
            }
            "CFB" => {
                cfb_mode::Decryptor::<$c>::inner_iv_slice_init(inner(), $iv)
                    .expect("lengths checked")
                    .decrypt(&mut buf);
                buf
            }
            _ => block_mode!($c, $mode, $enc, $key, $iv, &buf, $pad),
        }
    }};
}

/// Check the IV and, without padding or when decrypting, the data length.
fn check_block_args(
    cipher: &str,
    mode: &str,
    enc: bool,
    pad: bool,
    block: usize,
    iv: &[u8],
    data: &[u8],
) -> Result<()> {
    if mode != "ECB" {
        check_len("IV", iv.len(), &[block], &format!("{cipher}-{mode}"))?;
    }
    if matches!(mode, "CBC" | "ECB") && (!enc || !pad) && !data.len().is_multiple_of(block) {
        let what = if enc { "without padding, the input" } else { "the ciphertext" };
        return Err(Error::op(format!(
            "{cipher}-{mode}: {what} must be a multiple of {block} bytes, got {}",
            data.len()
        )));
    }
    Ok(())
}

fn aes(v: Value, a: &Args, enc: bool) -> Result<Value> {
    use aes::{Aes128, Aes192, Aes256};
    let key = key_bytes(a, "key", "key_format")?;
    let iv = key_bytes(a, "iv", "iv_format")?;
    let data = v.into_bytes();
    let mode = a.str("mode");
    check_len("key", key.len(), &[16, 24, 32], "AES")?;
    let out = match mode {
        "GCM" => {
            use aes_gcm::aead::{Aead, KeyInit, Payload};
            use aes_gcm::{AesGcm, Nonce, aead::consts::U12};
            check_len("IV", iv.len(), &[12], "AES-GCM")?;
            let nonce = Nonce::<U12>::try_from(iv.as_slice()).expect("length checked");
            let aad = key_bytes(a, "aad", "aad_format")?;
            let payload = Payload { msg: &data, aad: &aad };
            let res = match (key.len(), enc) {
                (16, true) => AesGcm::<Aes128, U12>::new_from_slice(&key).expect("checked").encrypt(&nonce, payload),
                (16, false) => AesGcm::<Aes128, U12>::new_from_slice(&key).expect("checked").decrypt(&nonce, payload),
                (24, true) => AesGcm::<Aes192, U12>::new_from_slice(&key).expect("checked").encrypt(&nonce, payload),
                (24, false) => AesGcm::<Aes192, U12>::new_from_slice(&key).expect("checked").decrypt(&nonce, payload),
                (_, true) => AesGcm::<Aes256, U12>::new_from_slice(&key).expect("checked").encrypt(&nonce, payload),
                (_, false) => AesGcm::<Aes256, U12>::new_from_slice(&key).expect("checked").decrypt(&nonce, payload),
            };
            res.map_err(|_| {
                Error::op("AES-GCM decryption failed: the tag doesn't match (wrong key, IV or aad, or altered data)")
            })?
        }
        _ => {
            let pad = a.str("padding") == "pkcs7";
            check_block_args("AES", mode, enc, pad, 16, &iv, &data)?;
            match key.len() {
                16 => any_mode!(Aes128, Ctr128BE, mode, enc, &key, &iv, data, pad),
                24 => any_mode!(Aes192, Ctr128BE, mode, enc, &key, &iv, data, pad),
                _ => any_mode!(Aes256, Ctr128BE, mode, enc, &key, &iv, data, pad),
            }
        }
    };
    Ok(Value::Bytes(out))
}

fn chacha(v: Value, a: &Args, enc: bool) -> Result<Value> {
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};
    use chacha20poly1305::{ChaCha20Poly1305, XChaCha20Poly1305};
    let key = key_bytes(a, "key", "key_format")?;
    let nonce = key_bytes(a, "nonce", "nonce_format")?;
    let aad = key_bytes(a, "aad", "aad_format")?;
    let data = v.into_bytes();
    check_len("key", key.len(), &[32], "ChaCha20-Poly1305")?;
    check_len("nonce", nonce.len(), &[12, 24], "ChaCha20-Poly1305")?;
    let payload = Payload { msg: &data, aad: &aad };
    let res = if nonce.len() == 12 {
        let c = ChaCha20Poly1305::new_from_slice(&key).expect("length checked");
        let n = chacha20poly1305::Nonce::try_from(nonce.as_slice()).expect("length checked");
        if enc { c.encrypt(&n, payload) } else { c.decrypt(&n, payload) }
    } else {
        let c = XChaCha20Poly1305::new_from_slice(&key).expect("length checked");
        let n = chacha20poly1305::XNonce::try_from(nonce.as_slice()).expect("length checked");
        if enc { c.encrypt(&n, payload) } else { c.decrypt(&n, payload) }
    };
    res.map(Value::Bytes).map_err(|_| {
        Error::op(
            "ChaCha20-Poly1305 decryption failed: the tag doesn't match (wrong key, nonce or aad, or altered data)",
        )
    })
}

fn des(v: Value, a: &Args, enc: bool) -> Result<Value> {
    use des::{Des, TdesEde2, TdesEde3};
    let key = key_bytes(a, "key", "key_format")?;
    let iv = key_bytes(a, "iv", "iv_format")?;
    let data = v.into_bytes();
    let mode = a.str("mode");
    let pad = a.str("padding") == "pkcs7";
    check_len("key", key.len(), &[8, 16, 24], "DES")?;
    check_block_args(if key.len() == 8 { "DES" } else { "3DES" }, mode, enc, pad, 8, &iv, &data)?;
    let out = match key.len() {
        8 => block_mode!(Des, mode, enc, &key, &iv, &data, pad),
        16 => block_mode!(TdesEde2, mode, enc, &key, &iv, &data, pad),
        _ => block_mode!(TdesEde3, mode, enc, &key, &iv, &data, pad),
    };
    Ok(Value::Bytes(out))
}

fn blowfish(v: Value, a: &Args, enc: bool) -> Result<Value> {
    let key = key_bytes(a, "key", "key_format")?;
    let iv = key_bytes(a, "iv", "iv_format")?;
    let data = v.into_bytes();
    let mode = a.str("mode");
    let pad = a.str("padding") == "pkcs7";
    if !(4..=56).contains(&key.len()) {
        return Err(Error::Arg(format!("Blowfish needs a 4- to 56-byte key, got {} bytes", key.len())));
    }
    check_block_args("Blowfish", mode, enc, pad, 8, &iv, &data)?;
    Ok(Value::Bytes(any_mode!(blowfish::Blowfish, Ctr64BE, mode, enc, &key, &iv, data, pad)))
}

fn sm4(v: Value, a: &Args, enc: bool) -> Result<Value> {
    let key = key_bytes(a, "key", "key_format")?;
    let iv = key_bytes(a, "iv", "iv_format")?;
    let data = v.into_bytes();
    let mode = a.str("mode");
    let pad = a.str("padding") == "pkcs7";
    check_len("key", key.len(), &[16], "SM4")?;
    check_block_args("SM4", mode, enc, pad, 16, &iv, &data)?;
    Ok(Value::Bytes(any_mode!(sm4::Sm4, Ctr128BE, mode, enc, &key, &iv, data, pad)))
}

#[cfg(test)]
mod tests {
    use crate::ops::test_util::{op, try_op};
    use crate::value::Value;

    fn hex(s: &str) -> Value {
        Value::Bytes(data_encoding::HEXLOWER.decode(s.as_bytes()).unwrap())
    }

    fn to_hex(v: Value) -> String {
        data_encoding::HEXLOWER.encode(&v.into_bytes())
    }

    fn args(pairs: &[(&'static str, &str)]) -> Vec<(&'static str, Value)> {
        pairs.iter().map(|(k, v)| (*k, Value::from(*v))).collect()
    }

    #[test]
    fn aes_known_answers() {
        // FIPS-197 appendix C.1 and C.3: one block, no padding.
        let pt = "00112233445566778899aabbccddeeff";
        for (key, ct) in [
            ("000102030405060708090a0b0c0d0e0f", "69c4e0d86a7b0430d8cdb78070b4c55a"),
            ("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f", "8ea2b7ca516745bfeafc49904b496089"),
        ] {
            let a = args(&[("key", key), ("mode", "ECB"), ("padding", "none")]);
            assert_eq!(to_hex(op("aes_encrypt", hex(pt), &a)), ct);
            assert_eq!(to_hex(op("aes_decrypt", hex(ct), &a)), pt);
        }
        // GCM spec (McGrew & Viega) test cases 2 and 4: ciphertext then tag.
        let a =
            args(&[("key", "00000000000000000000000000000000"), ("mode", "GCM"), ("iv", "000000000000000000000000")]);
        assert_eq!(
            to_hex(op("aes_encrypt", hex("00000000000000000000000000000000"), &a)),
            "0388dace60b6a392f328c2b971b2fe78ab6e47d42cec13bdf53a67b21257bddf"
        );
        let key = "feffe9928665731c6d6a8f9467308308";
        let pt = "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39";
        let ct = "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e0915bc94fbc3221a5db94fae95ae7121a47";
        let a = args(&[
            ("key", key),
            ("mode", "GCM"),
            ("iv", "cafebabefacedbaddecaf888"),
            ("aad", "feedfacedeadbeeffeedfacedeadbeefabaddad2"),
            ("aad_format", "hex"),
        ]);
        let enc = to_hex(op("aes_encrypt", hex(pt), &a));
        assert_eq!(enc, ct);
        assert_eq!(to_hex(op("aes_decrypt", hex(ct), &a)), pt);
        let a = args(&[("key", key), ("mode", "GCM"), ("iv", "cafebabefacedbaddecaf888")]);
        let enc = to_hex(op("aes_encrypt", hex(pt), &a));
        // A changed byte, the wrong aad or the wrong key fail.
        let mut bad = enc.clone();
        bad.replace_range(0..2, "00");
        assert!(try_op("aes_decrypt", hex(&bad), &a).unwrap_err().to_string().contains("tag"));
        let mut with_aad = a.clone();
        with_aad.push(("aad", "hello".into()));
        let sealed = op("aes_encrypt", hex(pt), &with_aad);
        assert!(try_op("aes_decrypt", sealed.clone(), &a).is_err());
        assert_eq!(to_hex(op("aes_decrypt", sealed, &with_aad)), pt);
    }

    #[test]
    fn chacha20_poly1305_rfc8439() {
        // RFC 8439 section 2.8.2.
        let pt = "Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let a = args(&[
            ("key", "808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f"),
            ("nonce", "070000004041424344454647"),
            ("aad", "50515253c0c1c2c3c4c5c6c7"),
            ("aad_format", "hex"),
        ]);
        let ct = to_hex(op("chacha20_poly1305_encrypt", pt, &a));
        assert!(ct.starts_with("d31a8d34648e60db7b86afbc53ef7ec2"), "{ct}");
        assert!(ct.ends_with("1ae10b594f09e26a7e902ecbd0600691"), "{ct}");
        assert_eq!(op("chacha20_poly1305_decrypt", hex(&ct), &a).into_bytes(), pt.as_bytes());
        let mut bad = ct.clone();
        bad.replace_range(0..2, "00");
        assert!(try_op("chacha20_poly1305_decrypt", hex(&bad), &a).unwrap_err().to_string().contains("tag"));
        // XChaCha20-Poly1305 with a 24-byte nonce.
        let x = args(&[("key", &"11".repeat(32)), ("nonce", &"22".repeat(24))]);
        let ct = op("chacha20_poly1305_encrypt", "hi", &x);
        assert_eq!(ct.clone().into_bytes().len(), 2 + 16);
        assert_eq!(op("chacha20_poly1305_decrypt", ct, &x).into_bytes(), b"hi");
        assert!(
            try_op("chacha20_poly1305_encrypt", "x", &args(&[("key", "00"), ("nonce", &"00".repeat(12))])).is_err()
        );
    }

    #[test]
    fn aes_and_des_round_trips_and_errors() {
        let msg = "attack at dawn, bring snacks";
        for (op_enc, op_dec, key, iv) in [
            ("aes_encrypt", "aes_decrypt", "0123456789abcdef0123456789abcdef", "00112233445566778899aabbccddeeff"),
            ("des_encrypt", "des_decrypt", "0123456789abcdef", "0011223344556677"),
            ("des_encrypt", "des_decrypt", "0123456789abcdeffedcba98765432100123456789abcdef", "0011223344556677"),
        ] {
            for mode in ["CBC", "ECB"] {
                let a = args(&[("key", key), ("iv", iv), ("mode", mode)]);
                let ct = op(op_enc, msg, &a);
                assert_ne!(ct, Value::Bytes(msg.as_bytes().to_vec()));
                assert_eq!(op(op_dec, ct, &a).into_bytes(), msg.as_bytes());
            }
        }
        let a = args(&[
            ("key", "k".repeat(16).as_str()),
            ("key_format", "text"),
            ("iv", "i".repeat(16).as_str()),
            ("iv_format", "text"),
            ("mode", "CTR"),
        ]);
        let ct = op("aes_encrypt", msg, &a);
        assert_eq!(ct.clone().into_bytes().len(), msg.len());
        assert_eq!(op("aes_decrypt", ct, &a).into_bytes(), msg.as_bytes());

        let err = |name: &str, input: Value, a: &[(&'static str, &str)]| {
            try_op(name, input, &args(a)).unwrap_err().to_string()
        };
        assert!(err("aes_encrypt", "x".into(), &[("key", "00")]).contains("16, 24, 32-byte key"));
        assert!(err("aes_encrypt", "x".into(), &[("key", &"00".repeat(16))]).contains("IV"));
        assert!(
            err("aes_encrypt", "x".into(), &[("key", &"00".repeat(16)), ("mode", "ECB"), ("padding", "none")])
                .contains("multiple of 16")
        );
        assert!(
            err("aes_decrypt", hex(&"00".repeat(16)), &[("key", &"00".repeat(16)), ("mode", "ECB")])
                .contains("padding")
        );
        assert!(err("des_encrypt", "x".into(), &[("key", &"00".repeat(7))]).contains("8, 16, 24-byte key"));
        assert!(err("aes_encrypt", "x".into(), &[("key", "zz")]).contains("not valid hex"));
    }

    #[test]
    fn blowfish_and_sm4_vectors() {
        // Schneier's Blowfish vectors and the SM4 standard's example (GB/T 32907 A.1).
        for (key, pt, ct) in [
            ("0000000000000000", "0000000000000000", "4ef997456198dd78"),
            ("ffffffffffffffff", "ffffffffffffffff", "51866fd5b85ecb8a"),
        ] {
            let a = args(&[("key", key), ("mode", "ECB"), ("padding", "none")]);
            assert_eq!(to_hex(op("blowfish_encrypt", hex(pt), &a)), ct);
            assert_eq!(to_hex(op("blowfish_decrypt", hex(ct), &a)), pt);
        }
        let k = "0123456789abcdeffedcba9876543210";
        let a = args(&[("key", k), ("mode", "ECB"), ("padding", "none")]);
        assert_eq!(to_hex(op("sm4_encrypt", hex(k), &a)), "681edf34d206965e86b3e94f536e4246");
        assert_eq!(to_hex(op("sm4_decrypt", hex("681edf34d206965e86b3e94f536e4246"), &a)), k);
        // Every mode round-trips, with a key length other than the maximum.
        let msg = "attack at dawn, bring snacks";
        for mode in ["CBC", "ECB", "CTR", "CFB", "OFB"] {
            for (enc, dec, key, iv) in [
                ("blowfish_encrypt", "blowfish_decrypt", "00112233445566778899aabbccddeeff", "0011223344556677"),
                ("sm4_encrypt", "sm4_decrypt", k, "00112233445566778899aabbccddeeff"),
                ("aes_encrypt", "aes_decrypt", k, "00112233445566778899aabbccddeeff"),
            ] {
                let a = args(&[("key", key), ("iv", iv), ("mode", mode)]);
                let ct = op(enc, msg, &a);
                assert_eq!(op(dec, ct, &a).into_bytes(), msg.as_bytes(), "{enc} {mode}");
            }
        }
        assert!(try_op("blowfish_encrypt", "x", &args(&[("key", "00")])).unwrap_err().to_string().contains("4- to 56"));
        assert!(
            try_op("sm4_encrypt", "x", &args(&[("key", k), ("mode", "CTR")])).unwrap_err().to_string().contains("IV")
        );
    }
}
