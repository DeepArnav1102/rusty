# Original Git command comparison

This inventory predates the [12 everyday commands](../README.md#everyday-commands). It is a historical comparison, not a list of installed commands. Run `rusty --help` for the current CLI.

The first eight sections cover **130 entries** from Git 2.56.1's command catalog. Descriptions explain the Git behavior. A missing name can overlap with existing Rusty functionality. Companion programs such as `gitk` and `scalar` run separately.

## Everyday commands and companion tools

| Name | Purpose |
|---|---|
| `am` | Turn emailed patches into commits. |
| `archive` | Export a snapshot as a tar or ZIP archive. |
| `backfill` | Download missing objects in a partial clone. |
| `bisect` | Narrow down which commit introduced a regression. |
| `bundle` | Package objects and references for offline transfer. |
| `cherry-pick` | Apply selected commits to the current branch. |
| `citool` | Open a graphical interface for making commits. |
| `clean` | Remove untracked files from the working tree. |
| `describe` | Name a commit relative to a nearby tag or reference. |
| `format-patch` | Export commits as email-ready patches. |
| `gc` | Reclaim space and optimize repository storage. |
| `gitk` | Browse commit history graphically. |
| `grep` | Search tracked files or saved snapshots for text. |
| `gui` | Open Git's graphical client. |
| `history` | Rewrite history using experimental editing operations. |
| `maintenance` | Run or schedule repository upkeep. |
| `mv` | Move or rename paths and stage the change. |
| `notes` | Attach annotations to objects without changing them. |
| `range-diff` | Compare two versions of a series of commits. |
| `restore` | Restore paths in the working tree or staging area. |
| `revert` | Record a new commit reversing an earlier change. |
| `scalar` | Configure and maintain large repositories. |
| `shortlog` | Summarize commits by author or another grouping. |
| `show` | Display a commit and its patch, or inspect another object. |
| `sparse-checkout` | Limit the working tree to selected paths. |
| `submodule` | Manage nested repositories pinned to specific commits. |
| `switch` | Switch to or create a branch. |
| `tag` | Create, list, delete or verify named release markers. |
| `worktree` | Manage multiple working directories sharing one repository. |

## Configuration and repository management

| Name | Purpose |
|---|---|
| `config` | Read and write Git settings. |
| `fast-export` | Stream repository history for migration. |
| `fast-import` | Build repository history from a data stream. |
| `filter-branch` | Rewrite history by running filters over commits. |
| `mergetool` | Open external tools to resolve conflicts. |
| `pack-refs` | Compact stored branch and tag references. |
| `prune` | Delete eligible unreachable objects. |
| `reflog` | Inspect and manage records of past reference positions. |
| `refs` | Inspect, verify or migrate reference storage. |
| `repack` | Reorganize stored objects into pack files. |
| `replace` | Substitute one object for another during lookups. |

## Inspection and diagnostics

| Name | Purpose |
|---|---|
| `annotate` | Show the last change to each line, similar to Rusty's `blame`. |
| `bugreport` | Collect system and repository details for a bug report. |
| `count-objects` | Report object counts and disk usage. |
| `diagnose` | Collect repository diagnostics in a ZIP archive. |
| `difftool` | View changes with an external comparison tool. |
| `gitweb` | Provide a web interface to Git repositories. |
| `instaweb` | Launch a local repository browser using gitweb. |
| `merge-tree` | Compute a merge without changing the index or working tree. |
| `rerere` | Record and reuse conflict resolutions. |
| `show-branch` | Compare commit histories across branches. |
| `verify-commit` | Check signatures on commits. |
| `verify-tag` | Check signatures on annotated tags. |
| `version` | Print version information; Rusty provides `--version`. |
| `whatchanged` | Show commits alongside the files they changed. |

## Email and other version-control systems

| Name | Purpose |
|---|---|
| `archimport` | Import history from GNU Arch. |
| `cvsexportcommit` | Export one commit to a CVS checkout. |
| `cvsimport` | Import CVS history. |
| `cvsserver` | Let CVS clients access a Git repository. |
| `imap-send` | Upload patch emails to an IMAP folder. |
| `p4` | Exchange changes with Perforce. |
| `quiltimport` | Import a Quilt patch series as commits. |
| `request-pull` | Generate a text summary requesting an upstream pull. |
| `send-email` | Send a series of patches by email. |
| `svn` | Exchange revisions with Subversion. |

## Low-level changes to files, objects and references

| Name | Purpose |
|---|---|
| `apply` | Apply a patch to files or the index without committing. |
| `checkout-index` | Copy staged files into the working tree. |
| `commit-graph` | Write and verify indexes that speed up history traversal. |
| `commit-tree` | Create a commit from a tree, parent IDs and message. |
| `index-pack` | Build an index for a pack file. |
| `merge-file` | Merge two versions of a file against a common base. |
| `merge-index` | Run a merge program on unresolved index entries. |
| `mktag` | Validate and write a tag object. |
| `mktree` | Build a tree from a text listing. |
| `multi-pack-index` | Maintain a combined index across multiple packs. |
| `pack-objects` | Collect objects into a compressed pack. |
| `prune-packed` | Remove loose copies of already packed objects. |
| `read-tree` | Load or merge trees into the staging index. |
| `replay` | Replay commits onto a new base without a working tree (experimental). |
| `symbolic-ref` | Read or change a reference pointing to another reference. |
| `unpack-objects` | Extract individual objects from a pack. |
| `update-index` | Modify staged entries directly. |
| `update-ref` | Update references with optional old-value checks. |

## Low-level queries

| Name | Purpose |
|---|---|
| `cat-file` | Read an object's contents, type or size. |
| `cherry` | Identify commits with no equivalent patch upstream. |
| `diff-files` | Compare working files with the index. |
| `diff-index` | Compare a saved tree with the index or working files. |
| `diff-pairs` | Compare supplied pairs of file objects and modes. |
| `diff-tree` | Compare two saved trees. |
| `for-each-ref` | List references using filters and custom formatting. |
| `for-each-repo` | Run a command across configured repositories. |
| `format-rev` | Format revision details on demand (experimental). |
| `get-tar-commit-id` | Read the commit ID embedded in a Git tar archive. |
| `last-modified` | Find when files last changed (experimental). |
| `ls-files` | List index and working-tree paths by status. |
| `ls-remote` | List references advertised by a remote. |
| `ls-tree` | List entries in a saved directory tree. |
| `merge-base` | Find common ancestors suitable for a merge. |
| `name-rev` | Express a commit relative to symbolic names. |
| `pack-redundant` | Find packs whose objects are stored elsewhere. |
| `repo` | Query repository properties. |
| `rev-list` | Walk and filter commits reachable from revisions. |
| `rev-parse` | Resolve revisions and report repository paths or options. |
| `show-index` | Print entries from a pack index. |
| `show-ref` | List or verify local references. |
| `unpack-file` | Write a stored file object to a temporary file. |
| `var` | Print computed Git values such as author identity. |
| `verify-pack` | Check a pack and its index for consistency. |

## Repository synchronization

| Name | Purpose |
|---|---|
| `daemon` | Serve repositories over Git's native protocol. |
| `fetch-pack` | Download missing objects from a Git server. |
| `http-backend` | Handle Git requests behind an HTTP server. |
| `send-pack` | Send objects and reference updates to a Git server. |
| `update-server-info` | Generate metadata for static repository hosting. |

## Internal helpers in the catalog

| Name | Purpose |
|---|---|
| `check-attr` | Show which file attributes apply to paths. |
| `check-mailmap` | Resolve contributor aliases to canonical identities. |
| `check-ref-format` | Validate a proposed reference name. |
| `column` | Arrange input in terminal columns. |
| `credential` | Ask credential helpers to retrieve, save or reject credentials. |
| `credential-cache` | Temporarily cache credentials in memory. |
| `credential-store` | Persist credentials in a plaintext file. |
| `fmt-merge-msg` | Generate a default merge commit message. |
| `hook` | Run a configured repository hook. |
| `interpret-trailers` | Parse or edit metadata lines at the end of commit messages. |
| `mailinfo` | Extract authorship, message and patch from an email. |
| `mailsplit` | Split a mailbox into individual messages. |
| `merge-one-file` | Resolve one file for `merge-index`. |
| `patch-id` | Compute a fingerprint for comparing patches. |
| `sh-i18n` | Provide translation support for Git shell scripts. |
| `sh-setup` | Provide shared setup routines for Git shell scripts. |
| `stripspace` | Normalize whitespace in text such as commit messages. |
| `url-parse` | Extract components of a repository URL. |

## Additional names outside the catalog

These 35 entries appear in the local built-in or installed command lists. Some are aliases, standalone programs or private helpers rather than independent features.

| Name | Purpose |
|---|---|
| `checkout--worker` | Write files for parallel checkout. |
| `credential-cache--daemon` | Maintain the in-memory credential cache. |
| `credential-libsecret` | Access credentials through the desktop secret service. |
| `difftool--helper` | Launch the selected external diff tool. |
| `fsck-objects` | Invoke the legacy name for `fsck`. |
| `fsmonitor--daemon` | Watch filesystem changes to speed up working-tree scans. |
| `gui--askpass` | Prompt graphically for credentials. |
| `gui--askyesno` | Display a graphical confirmation prompt. |
| `http-fetch` | Fetch objects over static HTTP. |
| `http-push` | Push objects over HTTP using WebDAV. |
| `init-db` | Invoke the legacy name for `init`. |
| `merge-octopus` | Merge several branch tips at once. |
| `merge-ours` | Record a merge while keeping the current tree. |
| `merge-recursive` | Invoke the recursive two-head merge strategy entry point. |
| `merge-recursive-ours` | Favor our side for conflicting changes. |
| `merge-recursive-theirs` | Favor their side for conflicting changes. |
| `merge-resolve` | Merge two heads using the resolve strategy. |
| `merge-subtree` | Adjust directory prefixes when merging related trees. |
| `pickaxe` | Invoke a legacy name for line attribution via `blame`. |
| `receive-pack` | Accept a push on the server. |
| `remote-ext` | Connect to a remote through an external command. |
| `remote-fd` | Connect through existing file descriptors. |
| `remote-ftp` | Access a repository over FTP. |
| `remote-ftps` | Access a repository over encrypted FTP. |
| `remote-http` | Handle remote operations over HTTP. |
| `remote-https` | Handle remote operations over HTTPS. |
| `sh-i18n--envsubst` | Substitute variables in translated shell messages. |
| `shell` | Restrict an SSH account to permitted Git operations. |
| `stage` | Stage changes using another name for `add`. |
| `submodule--helper` | Perform internal submodule operations. |
| `subtree` | Import, split or synchronize a project under a directory. |
| `upload-archive` | Serve a requested repository archive. |
| `upload-archive--writer` | Generate the archive for the server process. |
| `upload-pack` | Supply objects to clients fetching or cloning. |
| `web--browse` | Open a URL in the configured browser. |
