//! Stereo S16 → mono S16 downmix with −3 dB headroom (design D13).
//!
//! The XVF3800's on-chip AEC uses only the LEFT channel of its USB input as
//! the far-end reference (XMOS firmware spec). Feeding it true stereo would
//! leave the right channel unrepresented in the reference and break AEC for
//! any L≠R signal — so the daemon downmixes to mono before fan-out and
//! writes the same mono signal as dual-mono to both physical outputs.
//!
//! Formula: `out = ((L+R) * 23170 + 32768) >> 16` ≈ `(L+R) × 0.3535`,
//! which is `(L+R)/2 × 0.7071`. The 0.7071 = 1/√2 is the headroom factor:
//! L=R correlated → output = L × 0.7071 → −3 dB, well below clip.
//!
//! Attenuation reference (used by spec scenario "Stereo input is downmixed
//! before fan-out" and Phase 4 task 5.2 verification):
//! - L=R (mono-source content): −3 dB (just the headroom factor)
//! - L-only or R-only (one channel silent): −9 dB (−6 dB average + −3 dB headroom)
//! - Phase-inverted (L = −R, common stereo widening): ≈ 0 (intentional cancellation)

/// Downmix interleaved stereo S16 samples to mono S16 samples in-place
/// (mono_out gets the result). `stereo.len()` MUST equal `mono_out.len() * 2`.
pub fn downmix_stereo_to_mono(stereo: &[i16], mono_out: &mut [i16]) {
    debug_assert_eq!(stereo.len(), mono_out.len() * 2);
    for (i, frame) in stereo.chunks_exact(2).enumerate() {
        let sum = frame[0] as i32 + frame[1] as i32;
        // 23170 ≈ 32768 / √2 (Q15 representation of 0.7071, halved range).
        // +32768 + >>16 is fixed-point round-to-nearest then divide-by-65536,
        // yielding (L+R) × 0.3535 with one-LSB max rounding error.
        mono_out[i] = (((sum * 23170) + 32768) >> 16) as i16;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEAK: i16 = i16::MAX;

    fn within(actual: i16, expected: i32, tol: i32) -> bool {
        (actual as i32 - expected).abs() <= tol
    }

    #[test]
    fn silence_in_silence_out() {
        let stereo = [0i16; 8];
        let mut mono = [99i16; 4]; // sentinel
        downmix_stereo_to_mono(&stereo, &mut mono);
        assert!(mono.iter().all(|&x| x == 0), "{mono:?}");
    }

    #[test]
    fn l_only_attenuated_to_minus_9_db() {
        // L=PEAK, R=0 → expect ≈ PEAK × 0.3535 ≈ 11585 (≈ −9 dB).
        let stereo = [PEAK, 0, PEAK, 0];
        let mut mono = [0i16; 2];
        downmix_stereo_to_mono(&stereo, &mut mono);
        assert!(within(mono[0], 11585, 2), "L-only got {}", mono[0]);
        assert_eq!(mono[0], mono[1], "two L-only frames must downmix identically");
    }

    #[test]
    fn r_only_matches_l_only() {
        // Downmix is symmetric in L and R; R-only must give the same magnitude.
        let stereo = [0, PEAK, 0, PEAK];
        let mut mono = [0i16; 2];
        downmix_stereo_to_mono(&stereo, &mut mono);
        assert!(within(mono[0], 11585, 2), "R-only got {}", mono[0]);
    }

    #[test]
    fn l_eq_r_attenuated_to_minus_3_db() {
        // L=R=16384 (clean power of two) → output = 16384 × 0.7071 ≈ 11585.
        // Math: (16384+16384)*23170 + 32768 = 759_267_328; >> 16 = 11585.
        let stereo = [16384, 16384, 16384, 16384];
        let mut mono = [0i16; 2];
        downmix_stereo_to_mono(&stereo, &mut mono);
        assert!(within(mono[0], 11585, 1), "L=R got {}", mono[0]);
    }

    #[test]
    fn opposite_phase_cancels_to_silence() {
        let stereo = [16384, -16384, 16384, -16384];
        let mut mono = [0i16; 2];
        downmix_stereo_to_mono(&stereo, &mut mono);
        assert!(mono.iter().all(|&x| x.abs() <= 1), "{mono:?}");
    }

    #[test]
    fn correlated_peak_stays_below_clip() {
        // L=R=PEAK is the worst-case correlated input. The headroom factor
        // is the only thing standing between us and i16::MAX. Verify we land
        // around PEAK × 0.7071 ≈ 23170, comfortably below clip.
        let stereo = [PEAK, PEAK];
        let mut mono = [0i16; 1];
        downmix_stereo_to_mono(&stereo, &mut mono);
        assert!(within(mono[0], 23170, 2), "L=R=PEAK got {}", mono[0]);
        assert!(mono[0] < i16::MAX - 1000, "should have headroom, got {}", mono[0]);
    }
}
