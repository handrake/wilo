  (func $print_char (param $c i32)
    (local $len i32)
    (if (i32.lt_u (local.get $c) (i32.const 128))
      (then
        (i32.store8 (i32.const 8) (local.get $c))
        (local.set $len (i32.const 1)))
      (else
        (if (i32.lt_u (local.get $c) (i32.const 2048))
          (then
            (i32.store8 (i32.const 8) (i32.or (i32.const 192) (i32.shr_u (local.get $c) (i32.const 6))))
            (i32.store8 (i32.const 9) (i32.or (i32.const 128) (i32.and (local.get $c) (i32.const 63))))
            (local.set $len (i32.const 2)))
          (else
            (if (i32.lt_u (local.get $c) (i32.const 65536))
              (then
                (i32.store8 (i32.const 8) (i32.or (i32.const 224) (i32.shr_u (local.get $c) (i32.const 12))))
                (i32.store8 (i32.const 9) (i32.or (i32.const 128) (i32.and (i32.shr_u (local.get $c) (i32.const 6)) (i32.const 63))))
                (i32.store8 (i32.const 10) (i32.or (i32.const 128) (i32.and (local.get $c) (i32.const 63))))
                (local.set $len (i32.const 3)))
              (else
                (i32.store8 (i32.const 8) (i32.or (i32.const 240) (i32.shr_u (local.get $c) (i32.const 18))))
                (i32.store8 (i32.const 9) (i32.or (i32.const 128) (i32.and (i32.shr_u (local.get $c) (i32.const 12)) (i32.const 63))))
                (i32.store8 (i32.const 10) (i32.or (i32.const 128) (i32.and (i32.shr_u (local.get $c) (i32.const 6)) (i32.const 63))))
                (i32.store8 (i32.const 11) (i32.or (i32.const 128) (i32.and (local.get $c) (i32.const 63))))
                (local.set $len (i32.const 4))))))))
    (i32.store (i32.const 0) (i32.const 8))
    (i32.store (i32.const 4) (local.get $len))
    (drop (call $fd_write
      (i32.const 1)
      (i32.const 0)
      (i32.const 1)
      (i32.const 12))))

  (func $print_i64 (param $n i64)
    (local $neg i32)
    (local $u i64)
    (local $pos i32)
    (if (i64.lt_s (local.get $n) (i64.const 0))
      (then
        (local.set $neg (i32.const 1))
        (local.set $u (i64.sub (i64.const 0) (local.get $n))))
      (else
        (local.set $u (local.get $n))))
    (local.set $pos (i32.const 64))
    (if (i64.eqz (local.get $u))
      (then
        (local.set $pos (i32.sub (local.get $pos) (i32.const 1)))
        (i32.store8 (local.get $pos) (i32.const 48)))
      (else
        (block $done
          (loop $digits
            (br_if $done (i64.eqz (local.get $u)))
            (local.set $pos (i32.sub (local.get $pos) (i32.const 1)))
            (i32.store8
              (local.get $pos)
              (i32.add (i32.const 48) (i32.wrap_i64 (i64.rem_u (local.get $u) (i64.const 10)))))
            (local.set $u (i64.div_u (local.get $u) (i64.const 10)))
            (br $digits)))))
    (if (local.get $neg)
      (then
        (local.set $pos (i32.sub (local.get $pos) (i32.const 1)))
        (i32.store8 (local.get $pos) (i32.const 45))))
    (i32.store (i32.const 0) (local.get $pos))
    (i32.store (i32.const 4) (i32.sub (i32.const 64) (local.get $pos)))
    (drop (call $fd_write
      (i32.const 1)
      (i32.const 0)
      (i32.const 1)
      (i32.const 12))))

  (func $clock_ns (result i64)
    (drop (call $clock_time_get
      (i32.const 1)
      (i64.const 1)
      (i32.const 16)))
    (i64.load (i32.const 16)))
