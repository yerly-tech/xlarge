//! Move stored rows and permission grants from the names earlier builds used.

use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

pub async fn migrate_old_names(handle: &Handle, new_key: &str) -> Result<bool> {
    xlarge_platform::module_rename::move_earlier_names(handle, new_key).await
}
