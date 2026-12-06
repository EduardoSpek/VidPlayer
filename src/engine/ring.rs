//! Ring buffer de áudio intercalado em `f32`.
//!
//! Produtor (FFmpeg) e consumidor (WASAPI) compartilham este buffer através de
//! um mutex. O tamanho é fixo: memória previsível e nenhum crescimento
//! indefinido durante horas de reprodução.

pub struct AudioRing {
    buf: Vec<f32>,
    channels: usize,
    read: usize,
    write: usize,
    len: usize,
}

impl AudioRing {
    pub fn new(capacity_frames: usize, channels: usize) -> Self {
        let channels = channels.max(1);
        let capacity_frames = capacity_frames.max(1);
        Self {
            buf: vec![0.0; capacity_frames * channels],
            channels,
            read: 0,
            write: 0,
            len: 0,
        }
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn capacity_frames(&self) -> usize {
        self.buf.len() / self.channels
    }

    pub fn len_frames(&self) -> usize {
        self.len / self.channels
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.read = 0;
        self.write = 0;
        self.len = 0;
    }

    /// Copia o máximo possível de amostras (sempre múltiplas de canais).
    /// Retorna quantas amostras foram efetivamente escritas.
    pub fn push(&mut self, samples: &[f32]) -> usize {
        let capacity = self.buf.len();
        let channels = self.channels;
        let mut written = 0;
        while written + channels <= samples.len() {
            let free = capacity - self.len;
            if free < channels {
                break;
            }
            let mut chunk = (samples.len() - written).min(free);
            chunk -= chunk % channels;
            if chunk == 0 {
                break;
            }

            let first = chunk.min(capacity - self.write);
            self.buf[self.write..self.write + first]
                .copy_from_slice(&samples[written..written + first]);
            self.write = (self.write + first) % capacity;
            let remaining = chunk - first;
            if remaining > 0 {
                self.buf[..remaining].copy_from_slice(&samples[written + first..written + chunk]);
                self.write = remaining;
            }
            self.len += chunk;
            written += chunk;
        }
        written
    }

    /// Copia até `out.len()` amostras. Retorna quantas foram lidas.
    pub fn pop_into(&mut self, out: &mut [f32]) -> usize {
        let capacity = self.buf.len();
        let channels = self.channels;
        let mut read = 0;
        while read < out.len() && self.len > 0 {
            // O consumidor sempre recebe quadros completos: nunca dividir
            // amostras de canais diferentes entre duas escritas no dispositivo.
            let available = self.len.min(out.len() - read);
            let available = available - available % channels;
            if available == 0 {
                break;
            }
            let first = available.min(capacity - self.read);
            out[read..read + first].copy_from_slice(&self.buf[self.read..self.read + first]);
            self.read = (self.read + first) % capacity;
            let remaining = available - first;
            if remaining > 0 {
                out[read + first..read + available].copy_from_slice(&self.buf[..remaining]);
                self.read = remaining;
            }
            self.len -= available;
            read += available;
        }
        read
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_around_and_preserves_order() {
        let mut ring = AudioRing::new(4, 2);
        assert_eq!(ring.push(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]), 6);
        assert_eq!(ring.len_frames(), 3);

        let mut out = [0.0; 4];
        assert_eq!(ring.pop_into(&mut out), 4);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0]);

        // Seis amostras livres; a escrita atravessa o fim do vetor.
        assert_eq!(ring.push(&[7.0, 8.0, 9.0, 10.0]), 4);
        let mut out = [0.0; 6];
        assert_eq!(ring.pop_into(&mut out), 6);
        assert_eq!(out, [5.0, 6.0, 7.0, 8.0, 9.0, 10.0]);
        assert!(ring.is_empty());
    }

    #[test]
    fn push_is_limited_to_free_space() {
        let mut ring = AudioRing::new(2, 1);
        assert_eq!(ring.push(&[1.0, 2.0, 3.0]), 2);
        assert_eq!(ring.push(&[4.0]), 0);
    }

    #[test]
    fn partial_channel_frames_are_ignored() {
        let mut ring = AudioRing::new(4, 2);
        assert_eq!(ring.push(&[1.0, 2.0, 3.0]), 2);
        assert_eq!(ring.len_frames(), 1);
    }

    #[test]
    fn never_exceeds_capacity_under_mixed_traffic() {
        let mut ring = AudioRing::new(17, 2);
        let mut out = [0.0_f32; 7];
        for step in 0..2_000 {
            let count = (step % 11) * 2;
            let samples: Vec<f32> = (0..count).map(|value| value as f32).collect();
            let written = ring.push(&samples);
            assert_eq!(written % 2, 0);
            assert!(ring.len_frames() <= ring.capacity_frames());
            if step % 3 == 0 {
                let read = ring.pop_into(&mut out);
                assert_eq!(read % 2, 0);
                assert!(ring.len_frames() <= ring.capacity_frames());
            }
        }
    }
}
