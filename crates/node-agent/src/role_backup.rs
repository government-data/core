//! A role's critical volume dumped on its own machine before an update
//! (quality-sdk decision 0020, points 3, 4 and 7): the core asks by the
//! master's backup id, and the node stops the module's running services,
//! `cp`s each volume to a tar on its disk, reads each back to its end
//! marker ([`archive`]), starts the services again and reports.

pub mod archive;
