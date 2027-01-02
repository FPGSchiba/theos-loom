//! The slicer: writes two stories into its epic's `tickets/` folder in the output folder, has
//! them keyed (what the stop hook does in a real run) and commits them.

use std::path::Path;

use crate::{Ctx, git, stream};

/// A story file as the slicer writes it: no key yet, `origin: sliced`.
fn story(title: &str, parent: &str) -> String {
    format!(
        "---\ntype: story\ntitle: \"{title}\"\nparent: {parent}\ncovers: [\"R1\"]\norigin: sliced\n---\n\n\
         # {title}\n\n## Requirements\n\n1. **It works**\n   **Given** a cart\n   **When** {title}\n   \
         **Then** the total follows\n"
    )
}

/// The slicer's run.
pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    let out = ctx
        .brief
        .output_dir
        .clone()
        .ok_or("the brief has no output_dir")?;
    let epic = ctx.brief.epic.clone().ok_or("the brief has no epic")?;
    let out = Path::new(&out);
    // The brief's `epic` is the epic's folder; its stories go into the `tickets` folder in it.
    let parent = Path::new(&epic)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("the epic's folder has no name")?
        .to_owned();
    let folder = Path::new(&epic).join("tickets");
    let folder_text = folder.to_string_lossy().replace('\\', "/");
    if ctx.script.does("stories") {
        std::fs::create_dir_all(out.join(&folder)).map_err(|e| e.to_string())?;
        for (file, title) in [
            ("story-first.md", "the first slice"),
            ("story-second.md", "the second slice"),
        ] {
            std::fs::write(out.join(&folder).join(file), story(title, &parent))
                .map_err(|e| e.to_string())?;
        }
        loom_plan::keys::assign(out, Some(&epic)).map_err(|e| e.to_string())?;
        stream::say("two stories are written")?;
        ctx.report.step("stories");
    }
    if ctx.script.does("commit") {
        git::commit(out, &[&folder_text], "feat: slice the epic")?;
        ctx.report.step("commit");
    }
    Ok(())
}
