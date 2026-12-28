//! Unlink a checked entry only after it is in a private directory on the same filesystem.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io;

use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Mode, RenameFlags, Stat};
use rustix::io::Errno;

use super::{
    DIRECTORY, Directory, Identity, Kind, NO_FOLLOW, PRIVATE_DIRECTORY, kind_of, private_mode, sys,
};

const PREFIX: &str = ".desilt-pending-";

pub(super) struct Staged<'run> {
    parent: &'run Directory,
    name: &'run str,
    slot: String,
    id: Identity,
    fd: OwnedFd,
}

impl<'run> Staged<'run> {
    pub(super) fn move_entry(
        parent: &'run Directory,
        name: &'run str,
        expected: Identity,
        kind: Kind,
        before: impl FnOnce(&Stat) -> io::Result<()>,
    ) -> io::Result<Self> {
        super::check_name(name)?;
        let stage = Self::create(parent, name)?;
        parent.verify()?;
        let named = fs::statat(&parent.0.fd, name, NO_FOLLOW)?;
        if Identity::of(&named) != expected || kind_of(&named) != kind {
            return Err(io::ErrorKind::NotFound.into());
        }
        before(&named)?;
        fs::renameat_with(&parent.0.fd, name, &stage.fd, name, RenameFlags::NOREPLACE)?;
        let verified = parent.verify().and_then(|()| {
            let moved = fs::statat(&stage.fd, name, NO_FOLLOW)?;
            if Identity::of(&moved) == expected && kind_of(&moved) == kind {
                Ok(())
            } else {
                Err(io::ErrorKind::NotFound.into())
            }
        });
        match verified {
            Ok(()) => Ok(stage),
            Err(error) => Err(stage.rollback(error)),
        }
    }

    fn create(parent: &'run Directory, name: &'run str) -> io::Result<Self> {
        parent.verify()?;
        let metadata = fs::fstat(&parent.0.fd)?;
        let mode = Mode::from_raw_mode(metadata.st_mode);
        let owner_is_trusted = metadata.st_uid == sys::effective_user() || metadata.st_uid == 0;
        let others_can_rename =
            mode.intersects(Mode::WGRP | Mode::WOTH) && !mode.contains(Mode::SVTX);
        if !owner_is_trusted || others_can_rename {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        for _ in 0..16 {
            let nonce = RandomState::new().build_hasher().finish();
            let slot = format!("{PREFIX}{nonce:016x}");
            match fs::mkdirat(&parent.0.fd, slot.as_str(), PRIVATE_DIRECTORY) {
                Ok(()) => {
                    let fd = fs::openat(&parent.0.fd, slot.as_str(), DIRECTORY, Mode::empty())?;
                    let stat = fs::fstat(&fd)?;
                    if !private_mode(&stat) || parent.0.id.volume != super::sys::volume(&stat) {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                    return Ok(Self {
                        parent,
                        name,
                        slot,
                        id: Identity::of(&stat),
                        fd,
                    });
                }
                Err(Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    pub(super) fn fd(&self) -> &OwnedFd {
        &self.fd
    }

    pub(super) fn rename_to(&self, parent: &Directory, name: &str) -> io::Result<()> {
        fs::renameat_with(
            &self.fd,
            self.name,
            &parent.0.fd,
            name,
            RenameFlags::NOREPLACE,
        )?;
        Ok(())
    }

    pub(super) fn finish(self, result: io::Result<()>) -> io::Result<()> {
        result.map_err(|error| self.rollback(error))
    }

    pub(super) fn rollback(&self, cause: io::Error) -> io::Error {
        match fs::renameat_with(
            &self.fd,
            self.name,
            &self.parent.0.fd,
            self.name,
            RenameFlags::NOREPLACE,
        ) {
            Ok(()) => cause,
            Err(error) => {
                let kept = self.parent.0.path.join(&self.slot).join(self.name);
                io::Error::other(format!(
                    "{cause}. Could not return the staged entry ({error}). Kept at {}",
                    kept.display(),
                ))
            }
        }
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        let named = fs::statat(&self.parent.0.fd, self.slot.as_str(), NO_FOLLOW);
        if named
            .is_ok_and(|stat| Identity::of(&stat) == self.id && kind_of(&stat) == Kind::Directory)
        {
            // An entry whose rollback collided stays in the slot under its original name.
            fs::unlinkat(&self.parent.0.fd, self.slot.as_str(), AtFlags::REMOVEDIR).ok();
        }
    }
}
