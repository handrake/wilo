  (func $bytes_eq (param $a (ref $bytes)) (param $b (ref $bytes)) (result i32)
    (local $len i32)
    (local $i i32)
    (if (ref.eq (local.get $a) (local.get $b))
      (then (return (i32.const 1))))
    (local.set $len (array.len (local.get $a)))
    (if (i32.ne (local.get $len) (array.len (local.get $b)))
      (then (return (i32.const 0))))
    (block $done
      (loop $cmp
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (if (i32.ne
              (array.get_u $bytes (local.get $a) (local.get $i))
              (array.get_u $bytes (local.get $b) (local.get $i)))
          (then (return (i32.const 0))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $cmp)))
    (i32.const 1))

  (func $bytes_cmp (param $a (ref $bytes)) (param $b (ref $bytes)) (result i32)
    (local $la i32)
    (local $lb i32)
    (local $min i32)
    (local $i i32)
    (local $ca i32)
    (local $cb i32)
    (if (ref.eq (local.get $a) (local.get $b))
      (then (return (i32.const 0))))
    (local.set $la (array.len (local.get $a)))
    (local.set $lb (array.len (local.get $b)))
    (local.set $min (select (local.get $la) (local.get $lb) (i32.lt_u (local.get $la) (local.get $lb))))
    (block $done
      (loop $cmp
        (br_if $done (i32.ge_u (local.get $i) (local.get $min)))
        (local.set $ca (array.get_u $bytes (local.get $a) (local.get $i)))
        (local.set $cb (array.get_u $bytes (local.get $b) (local.get $i)))
        (if (i32.lt_u (local.get $ca) (local.get $cb))
          (then (return (i32.const -1))))
        (if (i32.gt_u (local.get $ca) (local.get $cb))
          (then (return (i32.const 1))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $cmp)))
    (if (i32.lt_u (local.get $la) (local.get $lb))
      (then (return (i32.const -1))))
    (if (i32.gt_u (local.get $la) (local.get $lb))
      (then (return (i32.const 1))))
    (i32.const 0))

  (func $bytes_get (param $b (ref $bytes)) (param $idx i64) (result i32)
    (if (i32.or
          (i64.lt_s (local.get $idx) (i64.const 0))
          (i64.ge_s (local.get $idx) (i64.extend_i32_u (array.len (local.get $b)))))
      (then (unreachable)))
    (array.get_u $bytes (local.get $b) (i32.wrap_i64 (local.get $idx))))

  (func $bytes_read_i32_le (param $b (ref $bytes)) (param $off i32) (result i32)
    (i32.or
      (i32.or
        (array.get_u $bytes (local.get $b) (local.get $off))
        (i32.shl (array.get_u $bytes (local.get $b) (i32.add (local.get $off) (i32.const 1))) (i32.const 8)))
      (i32.or
        (i32.shl (array.get_u $bytes (local.get $b) (i32.add (local.get $off) (i32.const 2))) (i32.const 16))
        (i32.shl (array.get_u $bytes (local.get $b) (i32.add (local.get $off) (i32.const 3))) (i32.const 24)))))

  (func $bytes_read_i32_be (param $b (ref $bytes)) (param $off i32) (result i32)
    (i32.or
      (i32.or
        (i32.shl (array.get_u $bytes (local.get $b) (local.get $off)) (i32.const 24))
        (i32.shl (array.get_u $bytes (local.get $b) (i32.add (local.get $off) (i32.const 1))) (i32.const 16)))
      (i32.or
        (i32.shl (array.get_u $bytes (local.get $b) (i32.add (local.get $off) (i32.const 2))) (i32.const 8))
        (array.get_u $bytes (local.get $b) (i32.add (local.get $off) (i32.const 3))))))

  (func $bytes_get_i32_le (param $b (ref $bytes)) (param $idx i64) (result i32)
    (if (i32.or
          (i64.lt_s (local.get $idx) (i64.const 0))
          (i64.gt_s (local.get $idx) (i64.sub (i64.extend_i32_u (array.len (local.get $b))) (i64.const 4))))
      (then (unreachable)))
    (return_call $bytes_read_i32_le (local.get $b) (i32.wrap_i64 (local.get $idx))))

  (func $bytes_get_i32_be (param $b (ref $bytes)) (param $idx i64) (result i32)
    (if (i32.or
          (i64.lt_s (local.get $idx) (i64.const 0))
          (i64.gt_s (local.get $idx) (i64.sub (i64.extend_i32_u (array.len (local.get $b))) (i64.const 4))))
      (then (unreachable)))
    (return_call $bytes_read_i32_be (local.get $b) (i32.wrap_i64 (local.get $idx))))

  (func $bytes_get_i64_le (param $b (ref $bytes)) (param $idx i64) (result i64)
    (local $off i32)
    (if (i32.or
          (i64.lt_s (local.get $idx) (i64.const 0))
          (i64.gt_s (local.get $idx) (i64.sub (i64.extend_i32_u (array.len (local.get $b))) (i64.const 8))))
      (then (unreachable)))
    (local.set $off (i32.wrap_i64 (local.get $idx)))
    (i64.or
      (i64.extend_i32_u (call $bytes_read_i32_le (local.get $b) (local.get $off)))
      (i64.shl
        (i64.extend_i32_u (call $bytes_read_i32_le (local.get $b) (i32.add (local.get $off) (i32.const 4))))
        (i64.const 32))))

  (func $bytes_get_i64_be (param $b (ref $bytes)) (param $idx i64) (result i64)
    (local $off i32)
    (if (i32.or
          (i64.lt_s (local.get $idx) (i64.const 0))
          (i64.gt_s (local.get $idx) (i64.sub (i64.extend_i32_u (array.len (local.get $b))) (i64.const 8))))
      (then (unreachable)))
    (local.set $off (i32.wrap_i64 (local.get $idx)))
    (i64.or
      (i64.shl
        (i64.extend_i32_u (call $bytes_read_i32_be (local.get $b) (local.get $off)))
        (i64.const 32))
      (i64.extend_i32_u (call $bytes_read_i32_be (local.get $b) (i32.add (local.get $off) (i32.const 4))))))

  (func $bytes_slice (param $b (ref $bytes)) (param $start i64) (param $end i64) (result (ref $bytes))
    (local $len i64)
    (local $n i32)
    (local $dst (ref null $bytes))
    (local.set $len (i64.extend_i32_u (array.len (local.get $b))))
    (if (i32.or
          (i64.lt_s (local.get $start) (i64.const 0))
          (i32.or
            (i64.lt_s (local.get $end) (local.get $start))
            (i64.gt_s (local.get $end) (local.get $len))))
      (then (unreachable)))
    (local.set $n (i32.wrap_i64 (i64.sub (local.get $end) (local.get $start))))
    (local.set $dst (array.new_default $bytes (local.get $n)))
    (array.copy $bytes $bytes (ref.as_non_null (local.get $dst)) (i32.const 0) (local.get $b) (i32.wrap_i64 (local.get $start)) (local.get $n))
    (ref.as_non_null (local.get $dst)))

  (func $bytes_concat (param $a (ref $bytes)) (param $b (ref $bytes)) (result (ref $bytes))
    (local $la i32)
    (local $lb i32)
    (local $total i64)
    (local $dst (ref null $bytes))
    (local.set $la (array.len (local.get $a)))
    (local.set $lb (array.len (local.get $b)))
    (local.set $total (i64.add (i64.extend_i32_u (local.get $la)) (i64.extend_i32_u (local.get $lb))))
    (if (i64.gt_s (local.get $total) (i64.const 2147483647))
      (then (unreachable)))
    (local.set $dst (array.new_default $bytes (i32.wrap_i64 (local.get $total))))
    (array.copy $bytes $bytes (ref.as_non_null (local.get $dst)) (i32.const 0) (local.get $a) (i32.const 0) (local.get $la))
    (array.copy $bytes $bytes (ref.as_non_null (local.get $dst)) (local.get $la) (local.get $b) (i32.const 0) (local.get $lb))
    (ref.as_non_null (local.get $dst)))

  (func $bytes_valid_utf8 (param $b (ref $bytes)) (result i32)
    (local $len i32)
    (local $i i32)
    (local $b0 i32)
    (local $b1 i32)
    (local $b2 i32)
    (local $b3 i32)
    (local.set $len (array.len (local.get $b)))
    (block $done
      (loop $scan
        (br_if $done (i32.ge_u (local.get $i) (local.get $len)))
        (local.set $b0 (array.get_u $bytes (local.get $b) (local.get $i)))
        (if (i32.le_u (local.get $b0) (i32.const 0x7f))
          (then
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $scan)))
        (if (i32.le_u (i32.sub (local.get $b0) (i32.const 0xc2)) (i32.const 0x1d))
          (then
            (if (i32.lt_u (i32.sub (local.get $len) (local.get $i)) (i32.const 2))
              (then (return (i32.const 0))))
            (local.set $b1 (array.get_u $bytes (local.get $b) (i32.add (local.get $i) (i32.const 1))))
            (if (i32.ne (i32.and (local.get $b1) (i32.const 0xc0)) (i32.const 0x80))
              (then (return (i32.const 0))))
            (local.set $i (i32.add (local.get $i) (i32.const 2)))
            (br $scan)))
        (if (i32.le_u (i32.sub (local.get $b0) (i32.const 0xe0)) (i32.const 0x0f))
          (then
            (if (i32.lt_u (i32.sub (local.get $len) (local.get $i)) (i32.const 3))
              (then (return (i32.const 0))))
            (local.set $b1 (array.get_u $bytes (local.get $b) (i32.add (local.get $i) (i32.const 1))))
            (local.set $b2 (array.get_u $bytes (local.get $b) (i32.add (local.get $i) (i32.const 2))))
            (if (i32.ne (i32.and (local.get $b2) (i32.const 0xc0)) (i32.const 0x80))
              (then (return (i32.const 0))))
            (if (i32.eq (local.get $b0) (i32.const 0xe0))
              (then
                (if (i32.gt_u (i32.sub (local.get $b1) (i32.const 0xa0)) (i32.const 0x1f))
                  (then (return (i32.const 0)))))
              (else
                (if (i32.eq (local.get $b0) (i32.const 0xed))
                  (then
                    (if (i32.gt_u (i32.sub (local.get $b1) (i32.const 0x80)) (i32.const 0x1f))
                      (then (return (i32.const 0)))))
                  (else
                    (if (i32.ne (i32.and (local.get $b1) (i32.const 0xc0)) (i32.const 0x80))
                      (then (return (i32.const 0))))))))
            (local.set $i (i32.add (local.get $i) (i32.const 3)))
            (br $scan)))
        (if (i32.le_u (i32.sub (local.get $b0) (i32.const 0xf0)) (i32.const 0x04))
          (then
            (if (i32.lt_u (i32.sub (local.get $len) (local.get $i)) (i32.const 4))
              (then (return (i32.const 0))))
            (local.set $b1 (array.get_u $bytes (local.get $b) (i32.add (local.get $i) (i32.const 1))))
            (local.set $b2 (array.get_u $bytes (local.get $b) (i32.add (local.get $i) (i32.const 2))))
            (local.set $b3 (array.get_u $bytes (local.get $b) (i32.add (local.get $i) (i32.const 3))))
            (if (i32.ne (i32.and (local.get $b2) (i32.const 0xc0)) (i32.const 0x80))
              (then (return (i32.const 0))))
            (if (i32.ne (i32.and (local.get $b3) (i32.const 0xc0)) (i32.const 0x80))
              (then (return (i32.const 0))))
            (if (i32.eq (local.get $b0) (i32.const 0xf0))
              (then
                (if (i32.gt_u (i32.sub (local.get $b1) (i32.const 0x90)) (i32.const 0x2f))
                  (then (return (i32.const 0)))))
              (else
                (if (i32.eq (local.get $b0) (i32.const 0xf4))
                  (then
                    (if (i32.gt_u (i32.sub (local.get $b1) (i32.const 0x80)) (i32.const 0x0f))
                      (then (return (i32.const 0)))))
                  (else
                    (if (i32.ne (i32.and (local.get $b1) (i32.const 0xc0)) (i32.const 0x80))
                      (then (return (i32.const 0))))))))
            (local.set $i (i32.add (local.get $i) (i32.const 4)))
            (br $scan)))
        (return (i32.const 0))))
    (i32.const 1))

  (func $bytes_make (param $n i64) (param $val i32) (result (ref $bytes))
    (if (i32.or (i64.lt_s (local.get $n) (i64.const 0)) (i64.gt_s (local.get $n) (i64.const 2147483647)))
      (then (unreachable)))
    (array.new $bytes (local.get $val) (i32.wrap_i64 (local.get $n))))

  (func $bytes_clone (param $b (ref $bytes)) (result (ref $bytes))
    (local $len i32)
    (local $dst (ref null $bytes))
    (local.set $len (array.len (local.get $b)))
    (local.set $dst (array.new_default $bytes (local.get $len)))
    (array.copy $bytes $bytes (ref.as_non_null (local.get $dst)) (i32.const 0) (local.get $b) (i32.const 0) (local.get $len))
    (ref.as_non_null (local.get $dst)))

  (func $bytes_set_mut (param $b (ref $bytes)) (param $idx i64) (param $val i32) (result (ref $bytes))
    (if (i32.or
          (i64.lt_s (local.get $idx) (i64.const 0))
          (i64.ge_s (local.get $idx) (i64.extend_i32_u (array.len (local.get $b)))))
      (then (unreachable)))
    (array.set $bytes (local.get $b) (i32.wrap_i64 (local.get $idx)) (local.get $val))
    (local.get $b))

  (func $bytes_swap_mut (param $b (ref $bytes)) (param $i i64) (param $j i64) (result (ref $bytes))
    (local $len i32)
    (local $ii i32)
    (local $jj i32)
    (local $tmp i32)
    (local.set $len (array.len (local.get $b)))
    (if (i32.or
          (i64.lt_s (local.get $i) (i64.const 0))
          (i64.ge_s (local.get $i) (i64.extend_i32_u (local.get $len))))
      (then (unreachable)))
    (if (i32.or
          (i64.lt_s (local.get $j) (i64.const 0))
          (i64.ge_s (local.get $j) (i64.extend_i32_u (local.get $len))))
      (then (unreachable)))
    (local.set $ii (i32.wrap_i64 (local.get $i)))
    (local.set $jj (i32.wrap_i64 (local.get $j)))
    (local.set $tmp (array.get_u $bytes (local.get $b) (local.get $ii)))
    (array.set $bytes (local.get $b) (local.get $ii) (array.get_u $bytes (local.get $b) (local.get $jj)))
    (array.set $bytes (local.get $b) (local.get $jj) (local.get $tmp))
    (local.get $b))
