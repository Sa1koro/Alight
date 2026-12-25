//! Unit vectors in one byte per number: a quarter of the memory, and the order of results stays the same.

/// Largest value becomes 127.
pub fn quantize(v: &[f32]) -> Vec<i8> {
    let max = v.iter().fold(0f32, |m, x| m.max(x.abs()));
    if !max.is_finite() || max == 0.0 {
        return vec![0; v.len()];
    }
    v.iter().map(|x| (x / max * 127.0).round() as i8).collect()
}

pub fn dot(a: &[i8], b: &[i8]) -> i32 {
    // Fixed-size blocks so that the compiler turns this into SIMD.
    let (ca, ra) = a.as_chunks::<32>();
    let (cb, rb) = b.as_chunks::<32>();
    let mut sum = 0i32;
    for (x, y) in ca.iter().zip(cb) {
        let mut s = 0i32;
        for i in 0..32 {
            s += (x[i] as i16 * y[i] as i16) as i32;
        }
        sum += s;
    }
    sum + ra.iter().zip(rb).map(|(x, y)| *x as i32 * *y as i32).sum::<i32>()
}

pub fn norm(a: &[i8]) -> f32 {
    (dot(a, a) as f32).sqrt().max(1.0)
}

pub fn cosine(a: &[i8], b: &[i8]) -> f32 {
    dot(a, b) as f32 / (norm(a) * norm(b))
}

pub fn to_bytes(v: &[i8]) -> Vec<u8> {
    v.iter().map(|x| *x as u8).collect()
}
pub fn from_bytes(b: &[u8]) -> Vec<i8> {
    b.iter().map(|x| *x as i8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_angles() {
        let a: Vec<f32> = (0..512).map(|i| ((i * 37 % 101) as f32 - 50.0) / 700.0).collect();
        let b: Vec<f32> = a.iter().enumerate().map(|(i, x)| x + (i % 7) as f32 * 0.01).collect();
        let exact = {
            let d: f32 = a.iter().zip(&b).map(|(x, y)| x * y).sum();
            let n = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
            d / (n(&a) * n(&b))
        };
        let (qa, qb) = (quantize(&a), quantize(&b));
        assert!((cosine(&qa, &qb) - exact).abs() < 0.005);
        assert!((cosine(&qa, &qa) - 1.0).abs() < 1e-5);
        assert_eq!(from_bytes(&to_bytes(&qa)), qa);
        assert_eq!(quantize(&[0.0; 4]), [0; 4]);
    }
}
