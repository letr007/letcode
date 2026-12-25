use super::*;

#[test]
fn quantization_matches_the_scalar_result() {
    let mut cases = vec![
        vec![],
        vec![0.0; 17],
        vec![-0.0; 17],
        vec![3.0; 17],
        vec![-3.0; 17],
        vec![f32::NAN; 17],
        vec![f32::INFINITY; 17],
        vec![f32::NEG_INFINITY; 17],
        vec![f32::MIN_POSITIVE; 17],
        vec![f32::from_bits(1); 17],
        vec![-f32::MAX, f32::MAX],
        vec![0.0, 255.0, 0.5, 1.5, 2.5, 253.5, 254.5, f32::NAN, -0.0],
        vec![-128.0, 127.0, -0.5, 0.5, 1.5, -1.5, -127.5, 126.5, f32::NAN],
    ];
    let mut state = 0x2545_f491u32;
    for len in [1, 7, 8, 9, 31, 2049] {
        let mut values = Vec::new();
        for _ in 0..len {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            values.push(f32::from_bits(state));
        }
        cases.push(values.clone());
        cases.push(values.into_iter().map(|v| v.sin() * 3.0).collect());
    }
    let mut want = vec![123; 4096];
    let mut got = want.clone();
    for values in cases {
        let (want_scale, want_zp) = quantize_scalar(&mut want, &values);
        let (got_scale, got_zp) = quantize_into(&mut got, &values);
        assert_eq!(want_scale.to_bits(), got_scale.to_bits());
        assert_eq!(want_zp, got_zp);
        assert_eq!(want, got);
    }
}

#[test]
fn the_packed_kernel_matches_the_scalar_one() {
    for (k, cols, rows) in [
        (6, 16, 4),
        (8, 32, 5),
        (18, 21, 5),
        (7, 16, 5),
        (384, 32, 65),
    ] {
        let mut state = 0x2545_f491u32;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as i8
        };
        let w: Vec<i8> = (0..k * cols).map(|_| next()).collect();
        let scale: Vec<f32> = (0..cols).map(|c| 0.25 + c as f32 * 0.03).collect();
        let zp: Vec<i32> = (0..cols).map(|c| c as i32 % 5 - 2).collect();
        let matrix = QMatrix::new(k, cols, w, scale, zp).expect("the matrix builds");
        let a: Vec<u8> = (0..rows * k)
            .map(|i| (i as u8).wrapping_mul(37).wrapping_add(11))
            .collect();

        let mut want_acc = vec![0i32; rows * cols];
        for r in 0..rows {
            matrix.kernel_scalar(
                &a[r * k..(r + 1) * k],
                &mut want_acc[r * cols..(r + 1) * cols],
            );
        }
        let mut got_acc = vec![0i32; 4 * cols];
        for first in (0..rows / 4 * 4).step_by(4) {
            matrix.kernel_rows(&a[first * k..(first + 4) * k], &mut got_acc);
            assert_eq!(
                want_acc[first * cols..(first + 4) * cols],
                got_acc[..4 * cols]
            );
        }
        for r in rows / 4 * 4..rows {
            matrix.kernel(&a[r * k..(r + 1) * k], &mut got_acc[..cols]);
            assert_eq!(want_acc[r * cols..(r + 1) * cols], got_acc[..cols]);
        }

        let (a_scale, azp) = (0.017, -3);
        let bias: Vec<f32> = (0..cols).map(|c| c as f32 * 0.01).collect();
        let mut got = vec![0f32; rows * cols];
        matrix.gemm(&a, rows, a_scale, azp, Some(&bias), &mut got);
        let mut want = vec![0f32; rows * cols];
        for r in 0..rows {
            let sum_a: i32 = a[r * k..(r + 1) * k].iter().map(|&v| i32::from(v)).sum();
            for c in 0..cols {
                let v = want_acc[r * cols + c] - azp * matrix.col_sum[c] - matrix.zp[c] * sum_a
                    + k as i32 * azp * matrix.zp[c];
                want[r * cols + c] = v as f32 * a_scale * matrix.scale[c] + bias[c];
            }
        }
        let want_bits: Vec<u32> = want.iter().map(|v| v.to_bits()).collect();
        let got_bits: Vec<u32> = got.iter().map(|v| v.to_bits()).collect();
        assert_eq!(want_bits, got_bits);
    }
}
