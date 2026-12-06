//! Política de seleção de quadros.
//!
//! O decodificador entrega quadros adiantados; a UI só deve exibir o quadro
//! mais recente cujo PTS já chegou. Quadros muito atrasados são descartados
//! para não transformar um engasgo momentâneo em atraso permanente.

use std::collections::VecDeque;

use super::video::VideoFrame;

pub struct FrameSelector {
    pub dropped: u64,
}

impl Default for FrameSelector {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameSelector {
    pub fn new() -> Self {
        Self { dropped: 0 }
    }

    /// Tolerância de "adiantado": meio quadro na taxa da fonte.
    pub fn early_tolerance(fps: f64) -> f64 {
        if fps.is_finite() && fps > 0.0 {
            0.5 / fps
        } else {
            0.008
        }
    }

    /// Consome da fila todos os quadros devidos até `now` e devolve o mais
    /// recente. `late_limit` define o atraso máximo aceitável.
    pub fn select(
        &mut self,
        queue: &mut VecDeque<VideoFrame>,
        now: f64,
        late_limit: f64,
        early_tolerance: f64,
    ) -> Option<VideoFrame> {
        let mut popped = 0_u64;
        let mut chosen = None;

        while let Some(front) = queue.front() {
            if front.pts > now + early_tolerance {
                break;
            }
            let frame = queue.pop_front().expect("fila verificada acima");
            popped += 1;
            if frame.pts >= now - late_limit {
                chosen = Some(frame);
            }
        }

        if chosen.is_some() {
            self.dropped += popped.saturating_sub(1);
        } else {
            self.dropped += popped;
        }
        chosen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(pts: f64) -> VideoFrame {
        VideoFrame {
            pts,
            width: 2,
            height: 2,
            data: vec![0; 16],
        }
    }

    #[test]
    fn waits_for_the_frame_to_be_due() {
        let mut queue = VecDeque::from([frame(0.0), frame(0.1)]);
        let mut selector = FrameSelector::new();
        assert!(selector.select(&mut queue, 0.0, 0.12, 0.008).is_some());
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn picks_the_newest_due_frame() {
        let mut queue = VecDeque::from([frame(0.0), frame(0.1), frame(0.2)]);
        let mut selector = FrameSelector::new();
        let picked = selector.select(&mut queue, 0.2, 0.12, 0.008).unwrap();
        assert_eq!(picked.pts, 0.2);
        assert_eq!(selector.dropped, 2);
    }

    #[test]
    fn drops_frames_that_are_too_late() {
        let mut queue = VecDeque::from([frame(0.0), frame(0.1), frame(0.5)]);
        let mut selector = FrameSelector::new();
        let picked = selector.select(&mut queue, 0.5, 0.12, 0.008).unwrap();
        assert_eq!(picked.pts, 0.5);
        assert_eq!(selector.dropped, 2);
    }

    #[test]
    fn late_only_frames_are_all_dropped() {
        let mut queue = VecDeque::from([frame(0.0), frame(0.1)]);
        let mut selector = FrameSelector::new();
        assert!(selector.select(&mut queue, 1.0, 0.12, 0.008).is_none());
        assert_eq!(selector.dropped, 2);
    }
}
