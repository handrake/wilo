# RFC-47: Formally Verified Binary Framing and UTF-8 Codecs (`std/bytes_codec.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-8 (`docs/rfcs/rfc-8.md`), RFC-21 (`docs/rfcs/rfc-21.md`), RFC-23 (`docs/rfcs/rfc-23.md`), RFC-35 (`docs/rfcs/rfc-35.md`), RFC-38 (`docs/rfcs/rfc-38.md`), RFC-43 (`docs/rfcs/rfc-43.md`)
- **Target:** Pure-Wilo verified binary framing, endian round-trip, 4 KiB page serialization, CRC-32 checksum, and UTF-8 boundary-safe string slicing library (`std/bytes_codec.wilo`) with zero runtime contract overhead

---

## 1. Summary

Wilo's `bytes` and freeze-on-exit `bytes-builder` primitives (RFC-8) enable compact binary serialization, wire protocols, and 4 KiB storage pages on the WasmGC heap without linear-memory pointers. However, binary codecs are notoriously error-prone: integer overflow in length-prefix checks (`off + len > total`), off-by-one endian reads, post-freeze traps on `bytes-builder`, unvalidated checksums, and UTF-8 boundary splits—such as `docs/known-issues.md` `#005`, where `(str-slice "안녕" 0 1)` produces an invalid-UTF-8 `str` contradicting RFC-8's `str` invariant.

RFC-47 introduces **`std/bytes_codec.wilo`**, a pure-Wilo verified standard-library module built on `std/option.wilo`, `std/result.wilo`, and `std/spec.wilo` that demonstrates systems-grade formal verification end-to-end:
1. **Verified Endian Codecs:** Total `i32`/`i64` little-endian and big-endian encoders/decoders with SMT bitvector (`QF_BV`) round-trip inverse theorems.
2. **Verified `bytes-builder` Framing & 4 KiB Page Serialization:** Length-prefixed frames and fixed 4096-byte pages verified under RFC-38's typestate `bytes-builder` discipline—proving zero post-freeze traps, zero bounds traps, zero-copy `bytes-builder-freeze` (`len == cap`), and exact `decode(encode(x)) == (Ok x)` round-trips.
3. **Verified UTF-8 Boundary Predicate & Total `str-slice-checked`:** A pure-Wilo `O(1)` `utf8-char-boundary?` check and total `str-slice-checked` / `bytes-to-str-checked` wrappers returning `(Result str CodecError)`, statically proving UTF-8 validity preservation and resolving `docs/known-issues.md` `#005` at the verified library level.
4. **Verified CRC-32 Frame Integrity:** Pure-Wilo IEEE 802.3 CRC-32 with proved termination, trap-freedom, slice-congruence, and checksum-validated decoding.

All contracts, ghost specs, and lemmas erase completely during normal `wilo build` / `wilo run` with zero runtime overhead.

### Goals (Milestone 47)
- Prove exact `decode(encode(x)) == (Ok x)` bitvector round-trip theorems for all `i32`/`i64` LE and BE codecs with total, overflow-safe bounds checking.
- Demonstrate end-to-end RFC-38 `bytes-builder` typestate verification on length-prefixed frames and 4 KiB pages (zero post-freeze traps, zero-copy freeze).
- Provide a verified `O(1)` `utf8-char-boundary?` predicate and total `str-slice-checked` / `bytes-to-str-checked` wrappers preserving UTF-8 validity.
- Prove termination, trap-freedom, and slice-congruence of pure-Wilo IEEE 802.3 CRC-32 checksums.

### Non-Goals
- Modifying the compiler's built-in `str-slice` WAT shim directly (covered in RFC-53; RFC-47 provides a verified total library API without breaking existing code).
- Implementing compression algorithms (LZ4/zstd) or cryptographic MACs/AEAD.
- Requiring linear-memory raw pointer access (everything stays on WasmGC `$bytes`/`$bytes_builder`).

---

## 2. Error Model & Core Types

`std/bytes_codec.wilo` depends only on `std/option.wilo` and `std/result.wilo` at runtime (plus `std/spec.wilo` under `wilo verify`):

```clojure
(deftype CodecError
  (UnexpectedEof i64 i64)         ;; needed, available
  (InvalidMagic i32)              ;; observed magic
  (UnsupportedVersion i32)        ;; observed version
  (PayloadTooLarge i64)           ;; declared payload length
  (ChecksumMismatch i32 i32)      ;; expected, actual
  (InvalidUtf8)
  (InvalidSliceBounds i64 i64)    ;; start, end
  (NotCharBoundary i64))          ;; offending byte index
```

Every decoder in `std/bytes_codec.wilo` is **`^pure ^total`**: on *any* arbitrary/untrusted `bytes` input and *any* `i64` offset (including negative values and `i64::MAX`), it never traps and always returns either `(Ok value)` or a descriptive `(Err CodecError)`.

---

## 3. Verified Endian Round-Trips (`i32` / `i64` LE & BE)

Safe checked decoders guard against signed `i64` addition overflow by writing `(< off 0)` or `(> off (- (bytes-len buf) width))` (matching RFC-8 Section 3.2):

```clojure
(defn ^pure ^total decode-i32-be [^bytes buf ^i64 off]
  (ensures [res]
    (if (and (<= 0 off) (<= off (- (bytes-len buf) 4)))
      (= res (Ok (bytes-get-i32-be buf off)))
      (= res (Err (UnexpectedEof 4
                    (if (or (< off 0) (> off (bytes-len buf)))
                      0
                      (- (bytes-len buf) off)))))))
  (let [n (bytes-len buf)]
    (if (or (< off 0) (> off (- n 4)))
      (Err (UnexpectedEof 4 (if (< off 0) 0 (if (> off n) 0 (- n off)))))
      (Ok (bytes-get-i32-be buf off)))))
```

Companion functions provide `encode-i32-le`, `decode-i32-le`, `encode-i32-be`, `decode-i32-be`, `encode-i64-le`, `decode-i64-le`, `encode-i64-be`, and `decode-i64-be`.

### Mechanized Bitvector Inverse Theorems (RFC-23)

Using SMT `QF_BV` semantics for `bytes-builder-push-i{32,64}-{le,be}` and `bytes-get-i{32,64}-{le,be}`, `std/bytes_codec.wilo` proves exact invertibility for every bit pattern (including negative numbers, `i32::MIN`, `i64::MIN`, and `0`):

```clojure
(deflemma lemma-i32-be-roundtrip [^i32 x]
  (ensures (= (decode-i32-be (encode-i32-be x) 0) (Ok x)))
  ;; Verified directly via QF_BV byte extraction/reconstruction axioms
  nil)

(deflemma lemma-i64-le-roundtrip [^i64 x]
  (ensures (= (decode-i64-le (encode-i64-le x) 0) (Ok x)))
  nil)
```

Symmetric lemmas (`lemma-i32-le-roundtrip`, `lemma-i64-be-roundtrip`) and offset-generalized `bytes-builder-set-i{32,64}-{le,be}` read-after-write lemmas (`lemma-builder-set-i64-le-get`) are exported for higher-level frame and page codecs.

---

## 4. Verified CRC-32 Checksum (`crc32-range` / `crc32-bytes`)

To avoid mutable global lookup tables while keeping the module 100% pure, `std/bytes_codec.wilo` implements bit-by-bit IEEE 802.3 CRC-32 (reflected polynomial `0xEDB88320` = `-306674912i32`):

```clojure
(defn ^pure ^total crc32--step-bits [^i32 crc ^i64 bit] -> i32
  (requires (and (<= 0 bit) (<= bit 8)))
  (decreases (- 8 bit))
  (if (= bit 8)
    crc
    (let [shifted (shr-u crc 1i32)
          next (if (!= (bit-and crc 1i32) 0i32)
                 (bit-xor shifted -306674912i32) ;; 0xEDB88320
                 shifted)]
      (crc32--step-bits next (+ bit 1)))))

(defn ^pure ^total crc32--loop [^bytes buf ^i64 i ^i64 end ^i32 crc] -> i32
  (requires (and (<= 0 i) (<= i end) (<= end (bytes-len buf))))
  (decreases (- end i))
  (if (= i end)
    (bit-xor crc -1i32) ;; final XOR with 0xFFFFFFFF
    (let [b (bytes-get buf i)
          next (crc32--step-bits (bit-xor crc b) 0)]
      (crc32--loop buf (+ i 1) end next))))

(defn ^pure ^total crc32-range [^bytes buf ^i64 start ^i64 end] -> i32
  (requires (and (<= 0 start) (<= start end) (<= end (bytes-len buf))))
  (crc32--loop buf start end -1i32))
```

- **Key proof (`lemma-crc32-slice-eq`):** By induction on `(- end i)`, if `(seq-slice (bytes-seq b1) s1 (+ s1 n)) == (seq-slice (bytes-seq b2) s2 (+ s2 n))`, then `(= (crc32-range b1 s1 (+ s1 n)) (crc32-range b2 s2 (+ s2 n)))`. This proves that computing CRC-32 over the prefix of an encoded frame matches the checksum recomputed during decoding.

---

## 5. Verified `bytes-builder` Framing and 4 KiB Pages (RFC-38)

### 5.1 Length-Prefixed Binary Frame Format

Wire layout (`16 + n` bytes total, `MAX_FRAME_PAYLOAD = 1073741824` = 1 GiB):
- `[0..4)`: Magic `1464421455i32` (`"WILO"`, big-endian)
- `[4..8)`: Format version `1i32` (big-endian)
- `[8..12)`: Payload byte length `n` as non-negative `i32` (big-endian)
- `[12..12+n)`: Raw payload bytes
- `[12+n..16+n)`: IEEE 802.3 CRC-32 over `[0..12+n)` (big-endian)

```clojure
(defn ^pure ^total frame-encode [^bytes payload]
  (requires (<= (bytes-len payload) 1073741824))
  (ensures [frame]
    (and (= (bytes-len frame) (+ 16 (bytes-len payload)))
         (= (bytes-get-i32-be frame 0) 1464421455i32)
         (= (bytes-get-i32-be frame 4) 1i32)
         (= (i32->i64-u (bytes-get-i32-be frame 8)) (bytes-len payload))
         (= (seq-slice (bytes-seq frame) 12 (+ 12 (bytes-len payload)))
            (bytes-seq payload))
         (= (bytes-get-i32-be frame (+ 12 (bytes-len payload)))
            (crc32-range frame 0 (+ 12 (bytes-len payload))))))
  (let [n (bytes-len payload)
        b (bytes-builder-with-capacity (+ 16 n))]
    (bytes-builder-push-i32-be b 1464421455i32)
    (bytes-builder-push-i32-be b 1i32)
    (bytes-builder-push-i32-be b (i64->i32 n))
    (bytes-builder-push-bytes b payload)
    ;; Compute CRC over frozen prefix or via running helper, then push 4-byte checksum
    ;; RFC-38 typestate tracks b: active -> ... -> active(len == cap == 16 + n) -> frozen!
    (let [crc (crc32-frame-header-and-payload 1464421455i32 1i32 n payload)]
      (bytes-builder-push-i32-be b crc)
      (bytes-builder-freeze b))))
```

RFC-38's linear/typestate `bytes-builder` verifier proves statically:
1. `b` is never used after `bytes-builder-freeze` (zero post-freeze traps).
2. At `bytes-builder-freeze b`, `(builder-len b) == (builder-cap b) == (+ 16 n)`, guaranteeing **zero-copy** freeze with no trim allocation.
3. **`lemma-frame-roundtrip`:** For every `payload` with `(<= (bytes-len payload) 1073741824)`, `(= (frame-decode (frame-encode payload)) (Ok payload))`.
4. **Tamper detection (`lemma-frame-checksum-sound`):** Whenever `frame-decode` returns `(Ok p)`, the stored 4-byte checksum equals `(crc32-range buf 0 (+ 12 (bytes-len p)))`, magic is `"WILO"`, version is `1`, and `(bytes-len buf) == (+ 16 (bytes-len p))`.

### 5.2 Fixed 4 KiB Page Serialization

`page-encode [page-id payload]` uses `(bytes-builder-zeroed 4096)` (pre-sized `len == cap == 4096`), writes a 16-byte header (`magic`, `page-id`, `payload-len`, `crc32`) via `bytes-builder-set-i{32,64}-be`, copies `payload` (`<= 4080` bytes) via `bytes-builder-set`, and freezes in `O(1)` zero-copy. `page-decode [page]` verifies `(= (bytes-len page) 4096)`, header bounds, and checksum, proving `(= (page-decode (page-encode id payload)) (Ok (tuple id payload)))`.

---

## 6. Verified UTF-8 Boundary Predicate & `str-slice-checked` (`#005`)

As documented in `docs/known-issues.md` `#005`, `str-slice` currently validates only byte bounds `0 <= start <= end <= (str-len s)` and can split a multi-byte UTF-8 scalar value, breaking RFC-8's invariant `(bytes-valid-utf8? (bytes-from-str s))`.

Because every valid UTF-8 scalar value starts with a non-continuation byte (`(b & 0xC0) != 0x80`, i.e. `(!= (bit-and b 192i32) 128i32)`), UTF-8 boundary checking on an already-valid `str` is **`O(1)`**:

```clojure
(defn ^pure ^total utf8-char-boundary? [^str s ^i64 i] -> bool
  (ensures [ok]
    (<=> ok (and (<= 0 i) (<= i (str-len s))
                 (or (= i 0) (= i (str-len s))
                     (!= (bit-and (str-byte-at s i) 192i32) 128i32)))))
  (let [n (str-len s)]
    (if (or (< i 0) (> i n))
      false
      (if (or (= i 0) (= i n))
        true
        (!= (bit-and (str-byte-at s i) 192i32) 128i32)))))

(defn ^pure ^total str-slice-checked [^str s ^i64 start ^i64 end]
  (requires (bytes-valid-utf8? (bytes-from-str s)))
  (ensures [res]
    (match res
      [(Ok sub)
       (and (bytes-valid-utf8? (bytes-from-str sub))
            (= (bytes-seq (bytes-from-str sub))
               (seq-slice (bytes-seq (bytes-from-str s)) start end)))]
      [(Err _)
       (or (< start 0) (< end start) (> end (str-len s))
           (not (utf8-char-boundary? s start))
           (not (utf8-char-boundary? s end)))]))
  (let [n (str-len s)]
    (if (or (< start 0) (< end start) (> end n))
      (Err (InvalidSliceBounds start end))
      (if (not (utf8-char-boundary? s start))
        (Err (NotCharBoundary start))
        (if (not (utf8-char-boundary? s end))
          (Err (NotCharBoundary end))
          (Ok (str-slice s start end)))))))
```

### UTF-8 Validity Preservation Theorem

Using the RFC-35 specification of `bytes-valid-utf8?` (valid 1/2/3/4-byte UTF-8 state machine rejecting overlongs, surrogates `U+D800..U+DFFF`, and `> U+10FFFF`), `std/bytes_codec.wilo` proves **`lemma-utf8-boundary-slice-valid`**: any sub-sequence `[start, end)` of a valid UTF-8 byte sequence where neither `start` nor `end` lands on a continuation byte `10xxxxxx` is itself a valid UTF-8 byte sequence.

Companion total wrappers:
- `bytes-to-str-checked [b]`: checks `(bytes-valid-utf8? b)` before calling `bytes-to-str`, proving the trap inside `bytes-to-str` is unreachable and returning `(Ok s)` iff `b` is valid UTF-8 (else `(Err (InvalidUtf8))`).
- `str-frame-encode [s]` / `str-frame-decode [buf]`: composes `frame-encode`/`frame-decode` with `bytes-from-str`/`bytes-to-str-checked`, proving `(= (str-frame-decode (str-frame-encode s)) (Ok s))` for any valid UTF-8 `str` `s`.

---

## 7. End-to-End Example

```clojure
;; Verify with: wilo verify std/spec.wilo std/option.wilo std/result.wilo std/bytes_codec.wilo app.wilo
;; Run with:    wilo run    std/option.wilo std/result.wilo std/bytes_codec.wilo app.wilo

(defn ^pure ^total safe-prefix-frame [^str s ^i64 cut]
  (requires (and (bytes-valid-utf8? (bytes-from-str s))
                 (<= (str-len s) 1073741824)))
  (ensures [res]
    (match res
      [(Ok decoded) (bytes-valid-utf8? (bytes-from-str decoded))]
      [(Err _) true]))
  (result-and-then
    (fn [sub] (str-frame-decode (str-frame-encode sub)))
    (str-slice-checked s 0 cut)))
```

On `(safe-prefix-frame "안녕" 1)`, `str-slice-checked` returns `(Err (NotCharBoundary 1))` instead of constructing an invalid UTF-8 string; on `(safe-prefix-frame "안녕" 3)`, it returns `(Ok "안")` with statically verified UTF-8 validity and CRC-32 round-trip integrity.

---

## 8. Verification Strategy

1. **Full `std/bytes_codec.wilo` verification (`wilo verify`):**
   - Discharge all 4 endian round-trip lemmas via `QF_BV`, `crc32-range` termination & `lemma-crc32-slice-eq`, RFC-38 typestate & zero-copy proofs for `frame-encode` and `page-encode`, `lemma-frame-roundtrip`, `lemma-page-roundtrip`, `lemma-utf8-boundary-slice-valid`, and totality/trap-freedom of every decoder on unconstrained `bytes`.
2. **Negative mutation tests (`tests/verify_bytes_codec.rs`):**
   - Reusing `b` after `bytes-builder-freeze` (RFC-38 violation), changing `(> off (- n 4))` to `(> (+ off 4) n)` (i64 overflow vulnerability), omitting the `end` boundary check in `str-slice-checked`, or flipping a CRC bit must fail `wilo verify`.
3. **Runtime & known-issue regression tests (`tests/sequences.rs`):**
   - Execute `encode`/`decode` round-trips, corrupted-magic / corrupted-checksum / truncated-buffer cases, 4 KiB page round-trips, and `(str-slice-checked "안녕" 0 1)` → `(Err (NotCharBoundary 1))` vs `(str-slice-checked "안녕" 0 3)` → `(Ok "안")` under `wasmtime`.
   - Confirm zero-overhead erasure: all ghost lemmas and contracts emit zero WAT instructions under `wilo build`.
