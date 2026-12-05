//! Abstract's file explorer (src/plugins/explorer): a 30-column sidebar on
//! the left that follows the current file and opens for directories
//! (`nvim .`). Its defaults are those; what differs is set here.

use wp_explorer::{Config, Project};

pub fn setup() {
    wp_explorer::setup(Config {
        // Projects as abstract-root finds them: the filter searches the
        // project you are in, not everything below a wide root.
        project: Some(Project::new(wp_root::root_of)),
        ..Default::default()
    });
}
