//! `cblas_sgemm` on the pure-Rust `gemm` crate, for builds without a system BLAS.

use super::{get_num_threads, CBLAS_NO_TRANS, CBLAS_ROW_MAJOR, CBLAS_TRANS};

/// Below this many multiply-adds, waking other threads costs more than it saves.
const MIN_PARALLEL_MACS: usize = 1 << 20;

/// `C = alpha * op(A) * op(B) + beta * C` for row-major matrices.
///
/// # Safety
/// The pointers must be valid for the given dimensions and strides, and `c`
/// must not overlap `a` or `b`.
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn cblas_sgemm(
    order: i32,
    transa: i32,
    transb: i32,
    m: i32,
    n: i32,
    k: i32,
    alpha: f32,
    a: *const f32,
    lda: i32,
    b: *const f32,
    ldb: i32,
    beta: f32,
    c: *mut f32,
    ldc: i32,
) {
    debug_assert_eq!(order, CBLAS_ROW_MAJOR);
    // (column stride, row stride) of op(X).
    let strides = |trans: i32, ld: i32| {
        debug_assert!(trans == CBLAS_NO_TRANS || trans == CBLAS_TRANS);
        if trans == CBLAS_TRANS {
            (ld as isize, 1)
        } else {
            (1, ld as isize)
        }
    };
    let (a_cs, a_rs) = strides(transa, lda);
    let (b_cs, b_rs) = strides(transb, ldb);
    let (m, n, k) = (m as usize, n as usize, k as usize);

    let threads = get_num_threads();
    let parallelism = if threads > 1 && m * n * k >= MIN_PARALLEL_MACS {
        gemm::Parallelism::Rayon(threads)
    } else {
        gemm::Parallelism::None
    };
    // `gemm` computes `alpha * dst + beta * lhs * rhs`, so the names swap.
    // `read_dst = false` also ignores uninitialized or NaN output, like BLAS.
    unsafe {
        gemm::gemm(
            m,
            n,
            k,
            c,
            1,
            ldc as isize,
            beta != 0.0,
            a,
            a_cs,
            a_rs,
            b,
            b_cs,
            b_rs,
            beta,
            alpha,
            false,
            false,
            false,
            parallelism,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matrix(len: usize, seed: u32) -> Vec<f32> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 16) as f32 / 32_768.0 - 1.0
            })
            .collect()
    }

    /// Checks both transpose modes, padded strides, scaling, and the serial and
    /// parallel paths against the textbook definition.
    #[test]
    fn matches_the_definition_of_sgemm() {
        for (m, n, k) in [(1, 1, 1), (3, 5, 7), (17, 33, 9), (130, 120, 110)] {
            for trans in [CBLAS_NO_TRANS, CBLAS_TRANS] {
                for (alpha, beta) in [(1.0, 0.0), (1.0, 1.0), (0.5, 2.0)] {
                    let (lda, ldc) = (k + 2, n + 3);
                    let ldb = if trans == CBLAS_TRANS { k } else { n } + 1;
                    let a = matrix(m * lda, 1);
                    let b = matrix(k.max(n) * ldb, 2);
                    let before = if beta == 0.0 {
                        vec![f32::NAN; m * ldc]
                    } else {
                        matrix(m * ldc, 3)
                    };
                    let mut c = before.clone();
                    unsafe {
                        cblas_sgemm(
                            CBLAS_ROW_MAJOR,
                            CBLAS_NO_TRANS,
                            trans,
                            m as i32,
                            n as i32,
                            k as i32,
                            alpha,
                            a.as_ptr(),
                            lda as i32,
                            b.as_ptr(),
                            ldb as i32,
                            beta,
                            c.as_mut_ptr(),
                            ldc as i32,
                        );
                    }
                    for row in 0..m {
                        for col in 0..ldc {
                            let index = row * ldc + col;
                            if col >= n {
                                assert_eq!(c[index].to_bits(), before[index].to_bits());
                                continue;
                            }
                            let product: f64 = (0..k)
                                .map(|i| {
                                    let b = if trans == CBLAS_TRANS {
                                        b[col * ldb + i]
                                    } else {
                                        b[i * ldb + col]
                                    };
                                    f64::from(a[row * lda + i]) * f64::from(b)
                                })
                                .sum();
                            let mut expected = f64::from(alpha) * product;
                            if beta != 0.0 {
                                expected += f64::from(beta) * f64::from(before[index]);
                            }
                            assert!(
                                (f64::from(c[index]) - expected).abs() < 1e-3,
                                "{m}x{n}x{k} at ({row}, {col}): {} != {expected}",
                                c[index]
                            );
                        }
                    }
                }
            }
        }
    }
}
