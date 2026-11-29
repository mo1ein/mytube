use anyhow::{Result, anyhow};
use objc2::{AnyThread, rc::autoreleasepool};
use objc2_foundation::{NSArray, NSData, NSDictionary};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest};
use std::path::Path;

pub(super) fn text(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path)?;
    autoreleasepool(|_| {
        let data = NSData::from_vec(bytes);
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &data,
            &NSDictionary::new(),
        );
        let request = VNRecognizeTextRequest::new();
        let requests = NSArray::from_slice(&[request.as_ref()]);
        handler.performRequests_error(&requests).map_err(|error| {
            anyhow!(
                "Vision could not recognize this frame: {}",
                error.localizedDescription()
            )
        })?;
        let lines: Vec<_> = request
            .results()
            .iter()
            .flat_map(|observations| observations.iter())
            .filter_map(|observation| observation.topCandidates(1).firstObject())
            .map(|candidate| candidate.string().to_string())
            .collect();
        Ok(lines.join("\n"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::ensure;

    #[test]
    #[ignore = "requires macOS Vision and ImageMagick to generate the text fixture"]
    fn recognizes_words_from_a_video_frame() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let frame = dir.path().join("text.png");
        let status = std::process::Command::new("magick")
            .args([
                "-size",
                "640x160",
                "xc:white",
                "-font",
                "assets/Roboto-Regular.ttf",
                "-pointsize",
                "50",
                "-fill",
                "black",
                "-gravity",
                "center",
                "-annotate",
                "0",
                "MyTube video",
            ])
            .arg(&frame)
            .status()?;
        ensure!(status.success(), "Could not create the text fixture");
        let recognized = text(&frame)?;
        assert!(
            recognized.to_lowercase().contains("mytube video"),
            "{recognized}"
        );
        Ok(())
    }
}
