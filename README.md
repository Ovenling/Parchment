# Parchment

Parchment is a native notebook for Linux, [Windows](#windows) and [Android](#android) from Ovenling, built with Rust and egui. Notes are pages of editable blocks. A database collects pages and shows them in tables, boards, and saved views embedded in other pages. The workspace lives in SQLite and works offline.

![Parchment’s Projects table with the Recipe notebook page open beside it](docs/images/screenshot.webp)

## Install and launch

Each [GitHub Release](https://github.com/Ovenling/Parchment/releases) groups
the Linux, Windows and Android downloads for one version.
[Verify your download](docs/releases.md#verify-a-download) before installing.

On x86-64 Linux, use the [native packages](docs/releases.md#choose-a-linux-package) for Debian 13,
Ubuntu 26.04 or Fedora 44. They install the editor, desktop
launcher, Quick Capture action and optional per-user sync service.

The flake targets x86_64 Linux. Both `packages.x86_64-linux` and `apps.x86_64-linux` export `default` and `parchment`. Run these commands from this directory with Nix flakes enabled.

```sh
nix run path:.
nix profile add path:.
```

Launch **Parchment** from your desktop menu. Your first workspace is called **Personal**. Click the workspace name above the page list or press **Ctrl+O** to switch, create a workspace or import an existing one. The pencil beside the active name renames the workspace on all linked devices. The same controls are available in **Settings → Workspace**.

Parchment remembers the last active workspace on this device. For a workspace outside the app's storage, run `parchment --workspace /path/to/workspace.sqlite3`. This opens the file in place without changing the normal startup workspace. A new path creates an empty workspace.

The name travels with the workspace. To show a name before unlock, Parchment keeps a local label outside the encrypted workspace. Enable **Settings → Workspace → Hide name when locked** to remove that label on this device and show **Locked workspace** instead. A previously unseen encrypted workspace gets its stored name after its first unlock.

Automatic discovery scans the Parchment data directory. Use **Ctrl+O** or `--workspace` to open a compatible workspace elsewhere.

Run `parchment --example` to explore Winter projects with the Recipe notebook open. It saves edits in a separate `example.sqlite3` alongside the default workspace. Change the budget or a supplier invoice to see the remaining amount update.

## Install on NixOS

These steps assume an existing NixOS flake. While the repository is private,
Nix needs GitHub read access to `Ovenling/Parchment` even when using Cachix.

**Without Cachix**, go straight to the installation steps below. Nix uses
your configured caches and builds any missing packages locally.

**With Cachix**, [enable the Ovenling cache](#enable-cachix-on-nixos) first.
Then follow the same steps. On x86-64 Linux, Nix can download a matching
build. Keep the app’s pinned inputs to maximize cache hits.

Add this input at the top level of your system’s `flake.nix`.

```nix
inputs.parchment.url = "github:Ovenling/Parchment/v0.1.2";
```

Bind the inputs in your existing `outputs` function with
`outputs = inputs@{ nixpkgs, ... }: ...`. Add the following entries to
your host’s `nixpkgs.lib.nixosSystem` module list, keeping your other modules.

```nix
modules = [
  ./configuration.nix
  inputs.parchment.nixosModules.default
  { services.parchment.enable = true; }
];
```

From the flake directory, replace `HOST` with the name under
`nixosConfigurations` and apply the configuration.

```sh
sudo nixos-rebuild switch --flake .#HOST
```

Keep the updated `flake.lock`. Launch **Parchment** from the application menu. The module also enables its user-session helpers.

### Enable Cachix on NixOS

This optional step trusts Ovenling’s signing key system-wide. Do it once
for all Ovenling apps. Add these settings inside `configuration.nix`,
appending to existing lists if present. The cache is public and needs no token.

```nix
nix.settings.substituters = [ "https://ovenling.cachix.org" ];
nix.settings.trusted-public-keys = [
  "ovenling.cachix.org-1:vqCffyVwImYT90BabnmfjphNsqCeiFj7KHYtrf/by10="
];
```

Before adding the app, rebuild with your host name and check that both
the URL and the signing key appear in the output.

```sh
sudo nixos-rebuild switch --flake .#HOST
grep -F ovenling.cachix.org /etc/nix/nix.conf
```

## Windows

On Windows 11 x64, [verify the installer](docs/releases.md#windows-11-x64) from the release and run `Parchment-0.1.2-x64-setup.exe` for version 0.1.2. The installer is unsigned. Setup installs Parchment for the signed-in account under `%LOCALAPPDATA%\Programs\Parchment`. The Start menu includes **Parchment** and **Quick capture**. On the final screen, **Add a shortcut to the desktop** is checked by default. Close the editor before upgrading or uninstalling.

Uninstalling keeps your data by default. Checking **Also permanently delete all Parchment app data** removes all notebooks, attachments, settings, Quick Unlock records and sync state in [Parchment’s app folders](#desktop-settings-and-storage). Back up any notebooks you want to keep first. Workspaces saved elsewhere are kept. Upgrades and silent uninstalls keep your data.

The editor uses Direct3D 12, Windows file pickers, the system clipboard and native notifications. Windows protects the device-specific PIN secret and AI credentials with DPAPI. Passwords, six-digit PINs, ChatGPT sign-in, OpenAI-compatible endpoints and the local MCP server are available. Hardware security keys and AI Bash commands are Linux-only.

**Background sync** runs as `parchmentd.exe` in your login session. Setup registers the helper at sign-in on every installation and upgrade. Only workspaces with **Settings → LAN sync → Sync in background** enabled participate. Turning this on starts the process if needed. You can run `parchmentd.exe --stop` to stop it. Signing out also stops it. There is no Windows Service. LAN discovery requires local network access for both executables. Setup leaves firewall rules unchanged.

To open an existing workspace in place, run the following in PowerShell with its actual path.

```powershell
& "$env:LOCALAPPDATA\Programs\Parchment\parchment.exe" --workspace "D:\Notes\Journal.sqlite3"
```

### Build the Windows installer

On x86_64 Linux, install stable Rust with the Windows GNU target. The optional devenv profile supplies MinGW-w64, static pthreads, Perl, Make and NSIS.

```sh
rustup target add --toolchain stable x86_64-pc-windows-gnu
devenv --profile windows shell -- windows-installer
```

With these tools on the path, `./packaging/windows/build.sh` also works directly. The release workflow uses Rust 1.97.1 and checks that the Cargo workspace version matches the tag. The unsigned installer is written under `$CARGO_TARGET_DIR/windows` (default `target/windows`). To refresh the Windows dependency notices, run `python3 tools/collect-rust-licenses.py --windows` after fetching the locked sources. Append `--check` to verify them.

## Android

The [signed release APK](docs/releases.md#android-release-signing) supports ARM64 phones and x86-64 emulators in one file. It targets Android 16 and requires Android 9 or later with OpenGL ES 3. Back up workspaces before replacing a development build signed with a different key. The native editor uses the [touch layout](#small-screens-and-touch), the system keyboard, text clipboard and Android Back navigation.

**Storage.** Parchment keeps live SQLite databases in private app storage. In **Pages**, tap the workspace name above the page list to switch, create or import workspaces. Parchment creates a separate copy when you choose an external file. Use **Back up workspace** to write an updated copy to a location you choose. Uninstalling the app removes private workspaces and device credentials.

**Security.** A workspace password works across all three platforms. An optional six-digit PIN unlocks it on this device. Android Keystore protects the local PIN secret and saved AI credentials. Keep the password for other devices and for recovery. FIDO2 unlock and AI Bash commands are Linux-only. Local MCP and command-line Quick capture are available on both desktops.

**LAN sync.** A phone and tablet can [pair directly](#lan-synchronization) over Wi-Fi. Open Parchment on both and choose **Sync now** on either one for an immediate exchange. Android pauses ordinary foreground sync when you leave the app.

- **Settings → LAN sync → Sync in background** lets Android check for nearby peers over Wi-Fi or Ethernet. Android schedules these checks at most once every 15 minutes and may delay them. Two sleeping devices can miss each other.
- **Keep syncing for 1 hour** starts a temporary session for all workspaces on this device with background sync enabled. Allow notifications so you can tap **Stop** at any time. Stopping the session leaves the periodic checks enabled. Keeping the device available uses more battery.

**Reminders.** Under **Settings → Notifications**, turn on **Notify when closed** for an unencrypted workspace and allow notifications. Android can wake Parchment for due reminders, including after reboot. Encrypted workspaces offer **Notify while locked** and keep reminder schedules in memory until the session ends. System alerts show counts and use the Android notification channel sound. Android can delay delivery.

**Files.** Choose images, attachments, Markdown and CSV files with the system picker. PDF previews use Android’s renderer. Text search inside PDFs requires Android 15 or later. Android PDF export and printing include text only.

### Build the APK

On x86_64 Linux, use a Rust toolchain with the Android target, JDK 17, Python 3, Perl, Make and an installed Android SDK. Set `JAVA_HOME` and `ANDROID_HOME`. The build selects the newest installed SDK-side NDK unless you set `ANDROID_NDK_ROOT`. The following versions were used for development.

```sh
sdkmanager "platforms;android-36" "build-tools;36.1.0" "platform-tools"
sdkmanager "ndk;$(cat android/ndk-version)"
rustup target add aarch64-linux-android x86_64-linux-android
./android/build.sh arm64-v8a
./android/build.sh x86_64
```

On NixOS, `devenv --profile android shell -- android-apk arm64-v8a` supplies the JDK and host build tools and uses the stable rustup toolchain. Install the Android targets for that toolchain first. The SDK and NDK tools need to run on the host, for example through nix-ld.

To build the unsigned release candidate for both architectures, run `./android/build.sh --unsigned` or `devenv --profile android shell -- android-apk --unsigned` on NixOS. This uses the stable NDK pinned in `android/ndk-version` (30.0.16248370), reads the workspace version from Cargo and the Android version code from `.github/release.json`, and writes `android/parchment-unsigned.apk` under the target directory. It never reads or creates a signing key. The release workflow uses Rust 1.97.1 with both targets installed.

Both development and release builds use the `android` Cargo profile. This profile inherits release settings, optimizes for size, uses link-time optimization with one code generation unit and aborts the affected process on a Rust panic. Android omits the desktop example notebook. The build compresses the icon search indexes and stores monochrome Lucide PNGs as grayscale with alpha. Individual icons still decode on demand.

The script checks 16 KiB native library alignment. Single-ABI development builds use and verify a local debug signing key. Their APKs are under `$CARGO_TARGET_DIR/android`, normally `target/android`. Keep the generated `debug.keystore` safe outside the build directory before running `cargo clean`. For future development builds, set `PARCHMENT_ANDROID_KEYSTORE` to the saved debug keystore. Release signing uses the [separate GitHub Actions configuration](docs/releases.md#android-release-signing).

## Commands and preferences

On Linux and Windows, **Settings → Appearance → Show tray icon** is on by default. Click the tray icon to bring Parchment forward. Right-click for **Settings**, **About Parchment** or **Quit Parchment**. Linux requires a StatusNotifierItem host with menu support.

Press **Ctrl+Shift+P** or use the command button beside the pane layout menu. Type part of a command, category or shortcut, then use ↑ and ↓ and press Enter. Escape returns to the previous field. Available commands follow the active pane. For example, focus a paragraph to see block and formatting actions.

Press **Ctrl+,** to open Settings. **Shortcuts** lets you filter commands and click a binding to edit it. On desktop, select **Record shortcut** before pressing a replacement. Use Ctrl or Alt with a key, or a function key from F1 through F12. Escape cancels recording. Clear a conflicting binding before reassigning it. You can reset one binding or restore all defaults. Standard clipboard shortcuts stay reserved. Ctrl+D in a table selection still fills down.

Under **Settings → Appearance → Sidebar**, choose whether to show **Search**, **AI chat**, **Today**, **Tasks & reminders** and **Quick capture**. Hiding a row leaves the feature and its shortcuts available. These choices apply across workspaces on this device.

On Linux and Windows, **App name and icon** defaults to **Auto**. On Windows and on Linux desktops with a detected title bar, Search moves up beside the sidebar controls. A hidden Search stays hidden. Auto checks the window frame on X11 and recognizes standard Plasma decorations on Wayland. Choose **Show** or **Hide** if your window manager uses a different layout.

Open **Settings → Theme** on desktop or **Settings → Appearance** on Android to choose from 20 dark and 20 light themes. Graphite is the default. Each group starts with eight plain themes, followed by twelve illustrated themes with separate navigation, editor and AI artwork. Split panes share a panorama. The AI chat dock, detached chat and thread history use a complementary palette in every theme. The illustrations are bundled for offline use.

**Ambient animations** appears alongside the theme gallery and has three levels. **Off** is the default. **Subtle** adds small movements such as steam curling above a cup or a butterfly opening its wings. **Lively** adds more activity, including Wildflower’s turning windmill, flocks of birds, and schools of fish in Deep Sea. The setting applies across illustrated themes on this device. Plain themes stay still. Desktop and Android target 30 frames per second and pause motion while you type or when the window is inactive. Theme changes leave the content of notes untouched.

In **Appearance**, you can also choose the body font, text size, line spacing and writing width. Full-width pages still use the available space. Use Ctrl+Plus and Ctrl+Minus to change interface scale from 80% to 160%, and Ctrl+0 to return to 100%. Appearance and editor shortcuts apply across workspaces on this device.

### Desktop settings and storage

Use **Ctrl+Page Up** and **Ctrl+Page Down** to move between Settings tabs. **About** below **OSS licenses** shows the version, build and system details. The tray’s **About Parchment** action opens this tab directly. Changes save automatically. **Ctrl+Z** and **Ctrl+Shift+Z** undo and redo reversible preferences. Credentials, device pairing and workspace operations stay outside that history.

| Contents | Linux default | Windows |
| --- | --- | --- |
| Writable preferences and Quick capture shortcut | `~/.config/ing.ovenl.parchment/config.toml` | `%APPDATA%\ing.ovenl.parchment\config.toml` |
| Default workspace and example notebook | `~/.local/share/ing.ovenl.parchment/` | `%LOCALAPPDATA%\ing.ovenl.parchment\` |
| Active workspace, labels, reminders, Quick unlock, local AI permissions and sync | `~/.local/state/ing.ovenl.parchment/` | `%LOCALAPPDATA%\ing.ovenl.parchment\` |

Linux respects `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_STATE_HOME`. Runtime sockets use `$XDG_RUNTIME_DIR/ing.ovenl.parchment/`. Keep the state directory private. Opening an external workspace leaves the notebook at its original location.

The editor writes `[preferences]` and its subtables. Quick capture uses `[global_shortcuts]` in the same file. For example, this sets 110% zoom and binds Quick capture on supported desktops.

```toml
[preferences.appearance]
zoom = 110

[global_shortcuts]
quick_capture = ["Ctrl+Alt+J"]
```

Home Manager writes managed shortcuts to `$XDG_CONFIG_HOME/ing.ovenl.parchment/config.nix.toml`. NixOS uses `/etc/xdg/ing.ovenl.parchment/config.nix.toml`. A writable shortcut takes precedence. Earlier desktop layouts are not imported automatically.

**Settings → OSS licenses** lists notices for fonts, icons, emoji, syntax definitions, native integrations and Rust dependencies. Search by component or license, open an entry to read or copy the notice offline, and choose **Source** to visit the upstream project.

## AI and local MCP

Both features start **off**. Enable each one independently in **Settings → AI** for the open workspace on this device. The provider and account settings are shared across enabled workspaces. Copies of a workspace require their own opt-in.

### Connect a provider

Turn on **AI for this workspace** and choose a provider.

- **ChatGPT** opens [Sign in with ChatGPT](https://developers.openai.com/siwc/token-sharing-open-source/sign-in) in your browser when you choose **Continue with ChatGPT**. Approve plan usage to let Parchment use your eligible plan or credit balance. The app connects directly to OpenAI. Choose a model or leave it on Automatic. **Manage usage** opens ChatGPT’s usage settings. A local installation is bound to one ChatGPT account.
- **OpenAI-compatible** takes a base URL such as `http://localhost:11434/v1`, a model ID and an optional API key. The server must support Chat Completions and the model needs function calling for workspace tools. Use HTTPS for remote servers. HTTP is accepted on loopback and on private IPs without a key.

On Android, switch back to Parchment as soon as the browser asks. Keep Parchment open while it finishes signing in. If the connection fails, **Check connection** tests access to OpenAI’s public verification keys without sending notes or credentials. Choose **Continue with ChatGPT** for a fresh sign-in attempt.

Parchment stores sign-in tokens and API keys using Secret Service on Linux, DPAPI on Windows or Android Keystore on Android. Opening a chat sends nothing. Each message in the side panel or floating window includes the active page or database title and ID. For a record it also identifies the parent database. The assistant can request the contents with a workspace tool. Full-page chats have no automatic page reference. Requests include your message, recent chat context and any data retrieved by tools. Explicit summaries include the relevant text. Review the provider and the workspace prompt before sending sensitive notes.

### Work with notes

- Open **AI chat** in the left sidebar to browse saved conversations by date, search titles or start a **New chat**. Select a thread to continue it on the full page. **Back to chats** returns to the list. **Open in side panel** moves the conversation beside your previous view.
- On a note, database or record, click the sparkles button in its toolbar to open the chat panel directly. Enter sends a message and Shift+Enter adds a line. Detach the panel to float it over the editor, or dock it again. Replies appear as they arrive on streaming providers. Parchment previews unfinished Markdown formatting while the text arrives. The saved reply uses the original Markdown. **Stop** keeps the partial reply marked as interrupted and leaves it out of the next prompt.
- Open a page’s menu and choose **Summarize page**. The answer stays in chat. It creates no workspace edit or undo step.
- Add an **AI summary** property and click **Generate** in a record. Click its value to read the full answer, copy it or regenerate it. **Generate all** in the column menu or summary popup processes every unlocked record outside Trash, including filtered-out records, one at a time. Stop from the progress bar to keep completed results. Failed requests leave existing summaries intact. Editing other fields does not refresh the saved summary.
- Insert **AI instructions** from the slash menu. Write instructions and leave the field to run them against the current page. **Edit** brings back the instructions. Loading an existing block does not run it. Results in blocks and cells are normal workspace data and can sync with the workspace.
- In **Ctrl+K**, choose **Ask AI** and submit a question. This mode can search and read notes, and shows sources in chat. Typing in search stays local.
- Add one optional **System prompt** page in AI settings or select **Use as AI system prompt** on an ordinary page. Its text is included in requests for chat, search, summaries and instruction blocks. Moving it to Trash suspends it. **Remove prompt role** keeps the note.

### Chat history and context

**New chat** starts a separate conversation. **Chat history** groups conversations by last activity in local time. Search by title, use ↑ and ↓ to select a chat and press Enter to reopen it. Right-click a chat or use its **⋯** menu to pin, unpin, rename or delete it. Pinned chats appear above the date groups, ordered by recent activity. Pinning a chat leaves the last active conversation unchanged. Unsent drafts stay in memory while you switch chats.

Parchment stores chats in the workspace database. New replies append to the conversation without rewriting older messages and photos. Workspace encryption and full database backups cover them. They stay out of LAN sync, note search and page history. The latest conversation resumes when you reopen chat with the same provider. Opening a conversation from another provider shows a notice before you continue it. AI instruction blocks and database summaries run independently of chat.

Ask chat or **Ctrl+K → Ask AI** about a previous conversation, for example “Which tree did we choose for the courtyard?” Parchment can search earlier chat titles and messages in this workspace and read relevant passages, even after context compaction. The **Earlier chats** links below a reply reopen the conversations it read. Use the return button to resume your conversation and draft.

History searches run locally. Matching excerpts and requested messages go to the current provider. Parchment asks before sharing results from a different provider. Unsent drafts, hidden working context and internal tool logs are excluded. The local MCP server has no chat history tools.

The paperclip beside **Including** shows which page, database or record goes with your next message. Select **×** to leave it out or **Include page** to add it again. The choice applies to the current item in this conversation. It doesn't remove earlier messages or disable the assistant's workspace tools. Sent messages keep a link labeled with the title at send time.

Paste an image into the chat field or drag image files onto it. Click a draft or sent thumbnail to enlarge it. Click the picture, click outside it or press Escape to close the preview. Remove a thumbnail with **×** before sending. You can send pictures with or without a question to a model that supports image input. Each message accepts up to four images. Parchment fits each image within 1,536 pixels on its longest side and 2 MiB, then saves the sent copy in the local transcript. A follow-up can include the most recent pictures that fit in the model's context. Earlier-chat search and automatic summaries omit the image bytes.

Parchment uses reported token counts when available. For a custom server, set **Context** in AI settings to the model’s window in tokens. The default is 32,768.

Around 80% of the window, Parchment asks the same model to condense older exchanges, aiming for about 60% usage. The summary request can consume plan or API quota. It has no tools and carries forward decisions, constraints, open questions and workspace references. If it fails, Parchment uses a shorter local extract. Recent exchanges stay verbatim where they fit, and the current question and workspace instructions stay intact. Compaction leaves the full transcript available in chat.

### Chat links and cards

Both sides of a conversation render Markdown, including tables, highlighted code, lists, links and equations. Use the copy button on an answer to copy its Markdown. Sources belong to the answer that used them.

Type **@** or **[[** and part of a page, record, block or database name. Use ↑ and ↓ to select a match. Enter inserts the title as a link. Backspace after a mention removes it in one step. Use → or the chevron beside a match to choose a preview, a property, or a database view instead. You can also drag a page from the sidebar. A mention sends a reference to your provider. The assistant can use the workspace tools to read it.

Click a database mention in the draft to configure a card. In the conversation, the sliders on a card change only its local filters, ordering and visible properties. Expand it for more space. **Save as view** creates a new view. **Insert into page** saves a view and links it from the active page. Switch **Live** to **Snapshot** to see the data from the original message. Reopened chats rebuild cards from the workspace and label that snapshot **At reopen**. Comparisons start as snapshots.

| Ask for | Examples |
| --- | --- |
| Note content | A small page preview, a specific paragraph, a code snippet, an equation, a saved bookmark, a gallery or a highlighted PDF excerpt |
| Navigation | A page tree, a relationship graph or embedded search results |
| Records | A filtered database, record, live property value, chart, metric, progress indicator, calendar, timeline or comparison |
| Actions | A checklist linked to its source tasks, a diff or a draft page, database or template |

Try `/tasks`, `/gallery` or `/search winter` in the composer. The assistant can also use the chat-only `show_embed` tool. Rendering a card neither changes notes nor fetches remote resources. Click a live task to update it, or use the explicit buttons on drafts to save them. These actions and generated cells support regular Undo. **AI changes** lists the edits performed by chat and MCP tools, with a diff and **Revert**.

### Local MCP and permissions

Enable **Local MCP server** and choose **Copy configuration** to connect an external Model Context Protocol client. The equivalent stdio command is `parchment --mcp --workspace "/path/to/workspace.sqlite3"`. Keep that workspace open and unlocked in Parchment. The adapter connects over a private Unix socket. Any program running as your local user can use the enabled tools. Only connect trusted clients and review how they handle notes.

| Action | Available in | Permission |
| --- | --- | --- |
| Search or read earlier chat threads | Chat and AI search | Prompts before sharing across providers |
| List or search items, read pages and databases | Chat and MCP | Runs immediately |
| Create, edit, copy, move, trash and restore pages | Chat and MCP | Runs immediately with **Revert** |
| Create and edit databases, properties and records | Chat and MCP | Runs immediately with **Revert** |
| Search the web, read a public web page, run Bash on Linux | Chat only | **Allow once** or **Deny** for every call |

Ask chat to “Copy my Project plan into Archive and name it Winter plan” or “Move Winter plan to the workspace root.” The MCP tools `copy_page` and `move_page` take a `page_id` and a destination `parent_id` (a page ID or `null` for the root). Omit `parent_id` on a copy to keep the same parent. Copies accept an optional `title` and return a new `page_id`. They include visible subpages, owned databases and their records. Internal links point to the copies. Moves preserve page IDs and existing links. Individual records can be copied within their database but cannot be moved out of it.

Open **AI changes** to inspect and revert individual edits from this session, including database structure changes. Parchment retains up to 60 changes until you lock or close the workspace. A revert stops if it would overwrite a newer edit to the affected data. Clear newer edits first if needed.

External tool results go back to the provider. Web search uses DuckDuckGo. Browsing reads text from one public URL and requires another approval to follow a redirect. The prompt shows the destination and decoded query parameters. Expand **Full URL** to inspect the exact request address. Bash runs as your user in your home directory, with a 30-second timeout and a 64 KiB output limit. Review the exact command before approving it. It can access files and the network, and Parchment cannot undo shell actions.

## LAN synchronization

Use the same build of Parchment and `parchmentd` on every linked device. Peers exchange individual cell changes, leaving unchanged attachments on their devices.

Pairing is optional and specific to one workspace. Each device keeps a complete local copy that works offline. Any two paired devices on the same LAN can exchange changes, even while the others are offline. A tablet can pass edits from your phone to your computer without all three being online together.

### Pair a device

1. On both devices, open **Settings → LAN sync** on the same trusted local network. Keep the workspaces unlocked and this screen open. Parchment gives each installation a random name such as **Golden Croissant**. Use the pencil to rename it, including when two devices have the same name. Other linked workspaces pick up the new name the next time foreground sync starts.
2. On the device with the workspace you want to share, choose **Share workspace** beside the receiving device under **Nearby devices**. The receiving device downloads a linked copy. After pairing, changes sync both ways.
3. Choose **Accept** on the receiving device, then **Confirm** on the sharing device. Only then does the receiving device see the workspace name. Pending requests expire after 60 seconds. You can decline or leave LAN sync before joining.
4. On the receiving device, check the workspace name. Choose **Keep separate** (the default) and **Create linked copy** to leave your current workspace untouched, or choose **Merge** to review what to copy. Turn on **Protect this copy with a password** to encrypt the new copy on this device.
5. To add another device, repeat these steps with any paired device. The others learn about it as they sync.

**Discovery and privacy.** The device name is visible on the local network while looking for devices. Discovered names do not authenticate a device. Pair with both devices in front of you. Parchment binds the invitation and both approvals to one encrypted connection. Workspace contents are sent only after you choose to join. Closing LAN sync ends discovery for new invitations. Linked devices can still locate each other using their pinned identities.

**Each device chooses its own password settings.** For example, you can sync an encrypted phone with a password-free computer. Sync traffic remains encrypted in either case. Update both devices before using different settings.

### Merging while joining

Choose **Merge → Review merge** to see what will be copied from the current workspace into the one you are joining. Check the list and confirm sharing before choosing **Merge and sync**. All current and future members of the destination can read the imported content. A password for the local copy only protects that device. Once other devices receive an update, deleting content cannot recall copies they have kept.

The import preserves both sets of pages, even when titles match. It brings over active databases and records, internal links, attachments, favorites, reminders, templates, saved searches and disabled copies of automation rules. The destination keeps its own daily note assignments, inbox and AI system prompt. The incoming pages remain ordinary pages. Trash, private chats, page history, device settings and unlock methods stay out of the import. If an active relation needs a database in Trash, restore that database or remove the relation before merging.

The original remains available separately. This is a one-time copy. Future edits sync both ways in the linked workspace only. Parchment checks workspace identities and prior imports to prevent copying the same workspace twice. If the source changes during review, review it again before confirming.

### Changes, conflicts and access

**Automatic sync** starts when a paired workspace opens. The **Sync now** refresh button beside the sync status exchanges saved changes immediately with reachable peers. The sidebar row above **Templates** opens LAN settings. Its device count includes current connections and peers active in the last 75 seconds. **Up to date** describes recent exchanges. Offline devices can still have unsent edits.

Each device numbers and signs its changes. Peers compare the latest sequence number they have from each device and exchange missing records. A change received along two paths is applied once. Independent edits, such as changes to separate blocks or database cells, merge automatically.

If sync pauses, open **Settings → LAN sync → Review changes**. Choose **Version A** or **Version B** for each conflict and select **Apply and sync**. If the changes cannot safely be combined, **Use selected copy** keeps one complete version and discards changes unique to the other. Choose **Review later** to defer the decision, then **Sync now** to resume review.

Each workspace has a unique sync identity. Matching filenames and page titles never trigger pairing. Devices verify signed membership and changes, and connect over [TLS 1.3](https://www.rfc-editor.org/rfc/rfc8446.html) with pinned device certificates. Any paired device can edit the workspace and authorize more devices.

- To remove another device, choose **Linked devices → ⋯ → Remove device… → Revoke access**. The removal takes effect on each peer when it receives the change. Previously downloaded data remains on the removed device.
- **Disconnect this device… → Disconnect** clears this copy's local pairing and sync history. The local notes and other devices' pairings remain intact.

**Scope and limits.** Sync includes pages, databases, trash, templates, attachments, reminders, saved searches and automation rules. Preferences, private AI chats, tabs, page history and unlock methods stay local. Backups and independent copies omit the journal and pairing credentials. The journal grows as you edit. A new member receives its full history, including any retained deleted content. Transfers use 1 MiB frames. A single compressed edit is limited to 256 MiB and the stored journal to 1 GB.

**Network requirements.** Discovery uses local multicast on UDP 35981. Invitations, foreground sync and background sync share TCP 35981. Multiple workspaces share the listener. If another application occupies the port, free it and retry. Update all devices together because older LAN clients cannot use the shared listener. Firewalls and Wi-Fi networks that isolate devices can block discovery or transfers.

### Background LAN sync on Linux

The package includes the editor (`parchment`) and headless sync daemon (`parchmentd`). Installing the package alone leaves background sync off. For a DEB or RPM installation, run `systemctl --user enable --now parchmentd.service` from the account that needs background sync. Use `systemctl --user disable --now parchmentd.service` to turn it off before removing the package.

For a declarative installation, choose one flake module to manage the user service. Each module is available as `default` or `parchment`.

The modules are disabled by default. Setting `services.parchment.enable = true;` installs the package and starts `parchmentd.service` with the systemd user manager. Setting it back to `false` removes the module’s package and unit declarations while keeping workspaces and sync registrations.

For Home Manager, import the module from a flake input named `parchment` with `inputs` available to the configuration.

```nix
{ inputs, ... }:
{
  imports = [ inputs.parchment.homeManagerModules.default ];
  services.parchment.enable = true;
}
```

NixOS installs the package system-wide. The `users` list limits which non-system accounts start the daemon. Omitting it or using `[ ]` allows all non-system accounts.

```nix
{ inputs, ... }:
{
  imports = [ inputs.parchment.nixosModules.parchment ];
  services.parchment = {
    enable = true;
    users = [ "alice" ];
    openFirewall = true;
  };
}
```

Both modules accept a `services.parchment.package` override containing both executables. The service runs `parchmentd` from that package’s binary output. Check `systemctl --user status parchmentd.service` from the selected account. The daemon stays idle until a workspace opts in.

Both modules default `services.parchment.openFirewall` to `false`. The NixOS module opens UDP and TCP 35981 on all interfaces when the system requests it or when any integrated Home Manager user enables both Parchment and the firewall option.

If Home Manager manages Parchment as part of NixOS, import `inputs.parchment.nixosModules.default` in the system configuration. Leave the system service disabled and set these options in the user's Home Manager configuration.

```nix
services.parchment = {
  enable = true;
  openFirewall = true;
};
```

Apply the NixOS configuration for firewall changes to take effect. Home Manager remains responsible for the package and user services. Standalone Home Manager cannot change the system firewall. In that case, import the NixOS module and set `services.parchment.openFirewall = true;` directly in NixOS.

Enable **Settings → LAN sync → Sync in background** for each workspace on each device that should continue syncing. The Linux daemon takes over when you lock, close or switch workspaces. The computer must be awake with the user service running. Changing workspace encryption disables background sync until you enable it again.

**Locked and closed copies.** An unencrypted workspace can merge changes directly in SQLite. For an encrypted workspace, the background worker exchanges sealed, signed changes without the password or content key. Unlock to merge them, update reminders and search, or review conflicts. Pairing requires the unlocked editor.

The Linux state directory `$XDG_STATE_HOME/ing.ovenl.parchment/sync` (default `~/.local/state/ing.ovenl.parchment/sync`) holds registrations, transport credentials and pending sealed changes. Keep it private. Moving or replacing a file requires opting in again. After an interrupted session, reopen and close the workspace normally to resume background sync. A failed import pauses sync and preserves pending files for recovery.

### Check offline propagation

1. Use a test workspace. Pair a phone with a tablet, then pair a Linux computer with the tablet. Keep the apps open and turn off **Sync in background** for this test.
2. Disconnect the computer from the network. Add a block on the phone and choose **Sync now**. Verify that the tablet has the new block.
3. Disconnect the phone. Reconnect the computer and sync it with the tablet. Check that the phone's edit arrived. Add another block on the computer and sync again.
4. Reconnect the phone and sync. Check that all three copies contain both blocks exactly once.

## Tabs and panes

Press **Ctrl+T** to find a page or database in a new tab. Ctrl-click or middle-click a sidebar entry or a database record to open it in another tab. Right-click a sidebar entry, tab, page link or backlink and choose **Open beside** to compare notes. A linked block opens at its location in the adjacent pane. Choose **Open in new tab** on a link to keep the current layout. Changes to a shared page appear in every open copy.

Each tab has its own history and selected database view. The mouse Back and Forward buttons navigate the active tab. Hold the right mouse button on either toolbar arrow to see the full history in that direction, then click an entry to jump to it.

Use the grid button at the top right to choose **Single**, **Side by side**, **Stacked**, **Large left**, **Large right**, or **Four panes**. Click a pane to make it active. Drag a tab along the strip to reorder it, or onto a pane to display it there. Drag a divider to resize panes and double-click it to reset the split. Double-click a tab to return to a single pane. The other notes stay open.

**Ctrl+Tab** and **Ctrl+Shift+Tab** switch tabs. **Ctrl+W** closes the active tab. Parchment restores the tabs, pane arrangement, divider positions and selected database views when you reopen the workspace.

### Small screens and touch

The phone header shows the current page, database or record name on up to two lines. Tap the name to see the full title and its actions, including favorites, the parent page and **Ask AI** when available. The gear opens **Settings**. When LAN sharing is active, the status icon beside it opens **LAN sync** directly. On desktop, drag the edge of the navigation panel, docked AI chat, record inspector or mind-map node editor to adjust its width.

On small screens, Settings opens a list grouped by **Your workspace**, **Preferences** and **About**. Tap a section to open it. Back returns to the list. Use **×** in a section to close Settings directly.

On Android, the bottom bar has **Pages**, **New** and **Search**. **Pages** opens the workspace full screen. Close it to return to your current tab. **New** offers pages, databases, templates and quick capture. **Search** finds pages and commands together. Choose **All**, **Pages** or **Actions** without retyping your query.

Tap the floating **Tabs** button above the bottom-right corner of the bar. The badge shows how many tabs are open. The list slides up with the active tab highlighted closest to the button. Tap a tab to switch to it, use its **×** to close it, or tap **New tab**. Tap outside the list or tap the down arrow to dismiss it. Android omits the browsing history arrows. Tap the table icon above a record to open its database.

On narrow desktop windows the active tab uses the full width. Widen the window to restore your split layout. The bottom bar also includes **Actions** for the command palette.

Tap a block to edit. Use **+** in the editing toolbar to pick a block, **…** for clipboard and formatting actions, and the checkmark to finish. Long-press a word and drag the handles to adjust the selection. Tap **…** beside a block for block actions. Long-press a page in the drawer for its menu or a navigation arrow for history.

Swipe to scroll through database views. In Table, Board, Calendar and Timeline, tap **Arrange** to drag columns, cards or dates. Tap **Done** to resume scrolling. Use **Select cells** in the table footer to drag out a range.

These layouts work on Android, Windows and Linux, including on touchscreens.

## Daily notes, capture and tasks

| Shortcut | Action |
| --- | --- |
| Ctrl+Shift+J | Open or create today's note |
| Ctrl+Shift+Q | Capture a note or task |
| Ctrl+Shift+T | Browse tasks and reminders |

**Today** opens an ordinary page in **Journal**, one per local date. Use the calendar button beside Today to browse other days. Dots mark existing entries. The arrow keys move by day or week, Page Up and Page Down change the month, and Enter or a double-click opens the selected date. Renaming or moving a daily note preserves its date. Restore a trashed note to use that date again, or delete it permanently to start fresh.

In the calendar, choose **Daily journal**, **Blank page** or a saved page template for new entries. The built-in journal has Priorities, Notes and Reflection sections. In a saved template, `{{date}}` expands to the selected date in YYYY-MM-DD format and `{{weekday}}` to its weekday name. Existing entries keep their contents.

**Quick capture** saves a note or task without leaving the current page. Choose Inbox, today's note or another writable page. The first capture into Inbox creates its page. For today's entry, tasks go under Priorities and notes under Notes when those level-two headings exist. Use the bell to set a task reminder. Ctrl+Enter saves and Escape cancels.

The desktop launcher's **Quick capture** action runs `parchment --capture`. It focuses the current workspace's window or opens a compact capture window if the notebook is closed. To target a specific file, use `parchment --capture --workspace PATH`. The in-app shortcut remains Ctrl+Shift+Q. If the workspace is locked, unlock it before entering the note. An already running window opens Quick capture after unlocking. A closed workspace opens in a compact unlock window.

#### Global Quick capture shortcut

On Windows, X11 and Wayland compositors that advertise `xx-hotkey-v1`, open **Settings → Shortcuts → Global shortcuts**. Click **Unbound** next to **Quick capture**, choose **Record shortcut**, then press the combination. Escape cancels recording. Click a shortcut in the popup to replace it. Changes save immediately. **Unbind** disables the action and **Restore** inherits your managed setting. The default is unbound.

The recorder reports conflicts before changing the binding. If a key is already in use, the existing shortcut stays in place.

This setting stays on this device. Edit `$XDG_CONFIG_HOME/ing.ovenl.parchment/config.toml` (normally `~/.config/ing.ovenl.parchment/config.toml`) or `%APPDATA%\ing.ovenl.parchment\config.toml`. For example, use the following to capture with Ctrl+Alt+J.

```toml
[global_shortcuts]
quick_capture = ["Ctrl+Alt+J"]
```

Home Manager and NixOS accept `services.parchment.settings.globalShortcuts.quickCapture = [ "Ctrl+Alt+J" ];`. The writable list overrides `config.nix.toml`. An empty list disables an inherited binding.

Parchment starts a per-user listener when you set a shortcut or launch the app with one configured. On Linux, `parchmentd --shortcuts` also works without enabling LAN sync. The Nix modules start the listener with the graphical session. Windows uses the signed-in user's `parchmentd.exe`. On other desktops, Parchment ignores the global setting and hides the control. You can still assign `parchment --capture` in your desktop settings.

**Tasks & reminders** brings together checklists from pages and records, including folded sections and nested layouts, with reminders from database date fields. Search by task, page or source. Initials, skipped letters and minor typos work too. For example, `pwt` matches “Plan winter trip”. You can combine terms from the task and its page. Closer matches come first within each time group. Filter by Open, Today, Reminders or Completed. Check or reopen tasks here to update the original blocks. Use ↑ and ↓ to select a result, Enter to reveal its source or Ctrl+Enter to open it in another tab. Empty, unscheduled checkboxes and content in Trash are omitted.

Hover a checklist and click the bell on the right to schedule a task. Choose a quick date, type a date or expand the calendar. Toggle Time off for an all-day task. Choose **Notify → None** to keep the date, time and repetition without alerts. Scheduled tasks stay in **Open** and appear in **Today** on the scheduled date. Use the calendar icon to edit a silent task. Choose **Apply** to save or **Clear** to remove the schedule. In the dashboard or reminder card, snooze an alert for 5, 15, 30 or 60 minutes or until 09:00 tomorrow. Dismiss acknowledges just that occurrence. Snoozing keeps the original date and recurrence. Completing the task stops its alerts.

### Notifications

When a reminder is due, a card appears above the page. Use the arrows to browse pending reminders, **Open** to reveal a task or record, or the minus button to minimize the card. The toolbar bell shows the pending count and reopens the card. Minimizing keeps the reminder pending. A new reminder or the end of a snooze brings the card back.

In **Settings → Notifications**, choose Chime, Droplet, Marimba, Glass or Knock and press **Preview** to hear it. Adjust the volume from 0 to 100% or press the speaker to mute without losing the volume setting. The default is Chime at 55% for reminders and errors. Confirmation sounds are opt-in. These controls affect sound only and are saved on this device.

Parchment plays one cue for a batch of new reminders. Opening the app or unlocking it displays already pending reminders quietly. The Linux package includes `paplay` for PulseAudio and PipeWire’s PulseAudio service. Parchment can also use `pw-play` when available. Visual alerts still work without audio.

For unencrypted workspaces, **Settings → Notifications → Notify when closed** enables desktop notifications for this file on this device. A read-only helper checks the saved workspace each minute and sends task and record titles through Windows notifications or `notify-send` on Linux. It keeps delivery receipts separate from the workspace so reopening the app doesn't repeat a desktop alert. The in-app reminder remains available for snoozing or dismissal. Open the workspace once after signing in to resume this service. Turning off the setting stops the helper at its next check.

## Mind maps

Choose **+ → New mind map** in the sidebar, or **Add mind map** from a page menu to nest it. Enter a title and press Enter to edit the central topic. Double-click a node or select it and choose **Edit node**. Every node uses the regular block editor, including the slash menu, images, widgets and database views. A node can contain several blocks. On narrow screens, **Done** returns to the canvas.

Select **Add child** to branch out. Drag a node to reposition its branch, or drop it onto another node to change its parent. Drag the lower-right corner of a node to resize it. Larger nodes show more blocks and wrap longer text. Double-click the corner or choose **Reset node size** to return to automatic sizing. Drag the background to pan, or drag with the middle or right mouse button anywhere on the map, including inside a node. Right-click a node without dragging to open its menu. Use the zoom and fit controls to see the entire map. The node menu also offers **Add sibling** and **Reset map layout**. Deleting a node keeps its children and moves them up one level.

Choose **Embed page** on the map toolbar to add a live page, mind map or database as a child of the selected node. A database starts with its first view. Click the chevron beside an embedded page to expand or collapse its contents in the node. In any block editor, type `/embed page` and choose a page or mind map. Choose **Show full page** to expand a preview inline or **Collapse page** to return to a compact view. The preview follows the original page, which you can open to edit. Removing the embed leaves the original intact. Nested page references stay compact, including when two pages embed each other.

For a live excerpt, choose **Embed blocks** on the map or type `/embed blocks` in a note. Choose a source page, check the blocks to display and press **Apply**. Searching preserves the checked rows. Enter toggles a result and Ctrl+Enter applies the selection. The excerpt follows edits and reordering in the source page. If a chosen block disappears, the embed marks it unavailable. Use the block count in the editor to change the selection or switch to **Whole page**.

Insert a **Database view** in a node to see records directly on the canvas. The compact view uses the saved filters, sorts and visible properties. The view reserves only its own height, leaving room for subsequent blocks. Resize the node to see more columns. Click a record to open it, or click the view title for the full database layout and editing controls.

## Writing

- Use **+** in the sidebar and choose **New page** to create a note. Click the title or body to edit in place. Clicking a folder opens its page and reveals its children. Use the chevron to collapse it.
- Drag a sidebar item to the upper or lower edge of a row to reorder it, or onto the middle of a page to nest it. The insertion line follows the new position and indentation. After a drop it fades while the page moves into place. Drop on **Workspace** or below the tree to return it to the root. Ctrl+Z undoes the move.
- Choose **Move page…** in the page menu and search for a destination by name or parent path. Use ↑ and ↓ and press Enter, or tap a result. **Workspace root** stays above the list and moves the page to the top level.
- Choose **Add subpage** from the page menu to create a nested page without adding a block. Use **Subpages** in the same menu to browse children, including those under a database record. Type `/child page` to create a subpage with a visible link. Removing the link keeps the subpage nested. Moving the child to Trash hides the link until you restore it.
- Type `/` in an empty block and start typing a block name. Use ↑ and ↓ to choose a result and Enter to insert it. Escape or a click outside the menu discards the unfinished command. While writing, Enter splits a block and Shift+Enter adds a line break.
- Click anywhere below the last block to continue writing. Parchment focuses the final empty block or adds a paragraph if needed.
- Press Ctrl+A once to select the current block's text or the contents of the focused field, including a table cell, caption or widget input. Press it again to select the entire page body, including attachments and folded blocks. This also works inside columns and tabbed sections. The page title stays separate.
- Drag within a block to select text. Crossing into another block switches the selection to whole blocks. Alternatively, drag from either side margin or upward from below the last block to select whole blocks, including widgets. Copy, cut, delete or type to replace the selection.
- Click a heading's chevron or press Ctrl+Enter in it to fold or expand its section. The section ends at the next heading of the same or higher level or when you leave the current indentation level.
- Type an inline equation between dollar signs, such as `$x^2 + y^2$`, or select text and click **Σ** in the formatting toolbar. Click the equation to edit its source. Unsupported expressions stay visible as text.
- Paste formatted text with Ctrl+V to keep headings, lists, quotes, code, links and inline styles. On Linux and Windows this uses the HTML version when the clipboard offers both HTML and plain text up to 2 MiB each. Parchment uses image descriptions without fetching remote images. Plain URLs still offer a bookmark preview.
- Select text and use the palette in the floating toolbar to change its text color or highlight. Each has nine colors and a default. **Clear formatting** keeps links and footnote references. Ctrl+B, Ctrl+I, Ctrl+U, Ctrl+Shift+S and Ctrl+E toggle bold, italic, underline, strikethrough and inline code.
- Click a block's handle and choose **Background** to tint the entire block. Choose **Default** to remove the color.
- Drag a block by its handle to the insertion line in the same pane, another pane, a column or a tabbed section. Drop it on an open page tab or a sidebar page to append it there. Locked pages reject moves. Ctrl+Z undoes the move.
- Click the handle for **Duplicate** (Ctrl+D while writing) or **Move to page…**. Both include indented children and folded sections. **Move to page…** appends the block to the destination and opens it. Moving a child-page block reparents its page. Duplicating it creates a link to the same child.
- Use **Lock page** in the page menu to prevent accidental edits to the title, icon, cover and blocks. Click the lock in the toolbar to unlock. You can still search, copy text, follow links and expand sections. Database properties and linked data stay live. Duplicates start unlocked.
- Press Ctrl+F to find text in the current page and Ctrl+H to show replacement controls. Enter and Shift+Enter step through matches. **Replace all** changes the whole page in one edit. Search covers the title, editable text, code and attachment captions, including folded blocks and nested layouts. Bookmark addresses, link targets, footnote markers, custom widget fields and database cells are excluded.
- Press Ctrl+K for recent pages or type to search. Page titles support initials, skipped letters and a single typo in queries of four or more characters. For example, `wknt` finds **Weekly notes**. Notes, attachment names, captions and database property values match by word prefix. Use the up and down arrows to select a result while continuing to type. Enter opens the selection, and Ctrl+Enter opens it in a new tab. Escape or a click on the dimmed background dismisses search.
- Use Ctrl+Shift+K to insert a link, Ctrl+Z to undo, and Ctrl+Shift+Z to redo.

### Linking pages and blocks

Type `@` or `[[` followed by a page or database name. Database matches have a **Database** label. Use ↑ or ↓ and Enter or Tab to accept a match, or click it. Closing an exact unique wiki link with `]]` also inserts it. Escape keeps the literal text. The inserted label is editable and the destination follows its ID.

Use **Ctrl+Shift+K → Blocks** to find a block by its text or the page title. A block reference follows the block when it moves. Hover over an internal link to preview it. Ctrl-click an inline link to follow it in another tab, or right-click to open its menu. A locked page also accepts ordinary clicks.

The expandable **backlinks** row below a page title leads to the exact places that reference it. The **Page graph** button beside the sidebar collapse button opens a map of links and database relations. Drag a node to reposition it, drag empty space to pan, scroll to zoom, or click a node to open it. The graph includes every page outside Trash. Search shows all matching pages and their immediate neighbors. In a dense graph, hover over a dot to see the page title or zoom in for icons and labels.

### Workspace search

Open **Ctrl+K** and choose **Filters** or type operators alongside your search words. Filters also work on their own. Use ↑ and ↓ or point to a result to read a preview. **Ctrl+Space** toggles the preview, which shares the list area in small windows. Enter opens the source and Ctrl+Enter opens it in another tab.

Type an operator such as `in:` and start typing a value. For example, `in: wi` suggests matching pages, databases and records. Click a suggestion or use ↑ and ↓ followed by Tab or Enter. The filter becomes a chip and the caret moves past it, ready for another filter or ordinary search words. Parchment quotes exact names automatically.

Click a chip to change its value, or use Backspace just after it to remove the filter. Escape dismisses suggestions first. The same controls work in the query field when editing a saved search.

| Example | Matches |
| --- | --- |
| `in:"Winter projects" lamp` | A page or database with that exact name and its descendants, including records |
| `in:winter type:task is:open` | Unchecked tasks under names containing “winter” |
| `type:record type:property planned` | Displayed property values on records |
| `type:heading type:code parser` | Headings or code blocks matching “parser” |
| `type:pdf invoice` | PDF filenames and pages with matching text |
| `is:favorite on:today` | Favorite pages edited today |
| `after:2026-11-30 before:2027-01-01` | Pages and records edited in December 2026 |
| `(rust OR python) AND tutorial` | A title, block, property or PDF page containing both a language and “tutorial” |
| `type:task AND is:open NOT travel` | Open tasks that don’t mention travel |
| `NOT type:record` | Pages outside databases |
| `type:code AND /issue-\d+/i` | Code blocks containing an identifier such as “ISSUE-42” |

Choose **Filters → Advanced search** or type uppercase `AND`, `OR` and `NOT`. Parentheses group alternatives. `NOT` applies first, then `AND`, then `OR`. Adjacent terms imply `AND`, so `rust NOT android` excludes hits that also match “android”. Lowercase words such as “and” remain searchable. Quote a literal operator, as in `"OR"`.

Each result matches in one place. Two separate blocks cannot satisfy an `AND` together. With only exclusions, such as `NOT /draft/i`, each page is listed once if none of its searchable content matches the excluded expression. Ordinary terms keep fuzzy title matching and word-prefix matching elsewhere.

Use `/pattern/` for a case-sensitive regular expression. Append `i` to ignore case, `m` for line anchors, `s` to let a dot match newlines or `x` to ignore unescaped whitespace. Escape a slash as `\/` or use `regex:"path/to/file"`. Boolean and regex searches can be saved. **Replace…** is available for literal searches with optional filters.

Use `type:page` for ordinary pages and `type:record` for database records. Other types include `title`, `text`, `quote`, `list`, `bookmark`, `link`, `image`, `file`, `table`, `equation`, `callout`, `toggle` and `widget`. Use `is:locked` or `is:done` for locked pages or checked tasks. To search for a literal operator, put the whole term in quotes.

Dates use the last content edit in local time. `before:` and `after:` exclude the date itself. Use `on:` for an exact day. All three accept YYYY-MM-DD, `today`, `yesterday` or `tomorrow`. Older pages without a recorded edit date appear in date filters after their next content edit.

Use **Save** or **Ctrl+S** to name a query. **Saved** runs it against the current workspace. Use the pencil beside an entry to rename it, edit the query or delete it. Only named searches are stored.

Ctrl+K includes formatted values such as statuses, dates, currencies, related record names, attachment filenames, formula results and rollups. When several fields match, search shows the strongest matching field for each record. Opening the result highlights the field and temporarily reveals it in that tab even if hidden on the record page. Saved visibility settings stay unchanged. Archived fields and records in Trash are excluded.

Search reads selectable text from PDF viewers, attached PDF files and database file properties locally with Poppler. Opening a text match jumps to the numbered page. Use the magnifier in a viewer, then Enter or Shift+Enter, to move between matching pages. Image-only scans need a text layer. Extraction is limited to 8 MiB of text and 20,000 pages per file, with a 64 MiB in-memory index budget.

### Workspace find and replace

Use **Ctrl+Shift+H** to find literal text across the workspace. Choosing **Replace…** in Ctrl+K carries over the search terms and filters. **Search all pages** clears the filters. The replacement preview includes every eligible match, even beyond the first 100 results shown by Ctrl+K.

Choose titles, blocks or plain text properties. Use **Match case** or **Whole words** to narrow the results. Folded and nested text, code and attachment captions are included. Locked pages, Trash, archived fields, computed values, bookmark addresses, link destinations and PDF contents are left alone. Deselect individual matches or whole pages, then choose **Review changes** and confirm. An empty replacement removes the selected text. Ctrl+Z undoes the entire operation.

### Markdown shortcuts

In **Settings → Appearance → Block editing**, choose **Visual editing with Markdown on double-click** to edit a text block’s inline Markdown in place. Single-click to edit visually as usual. Press **Ctrl+Enter** or click outside to keep the changes. **Escape** restores the original text.

For colored text and highlights, use a span such as `<span style="color: red; background-color: blue">Hi</span>`. You can use either property alone. Markdown export keeps these colors in spans. Other readers may hide the styles.

Type a prefix at the beginning of a paragraph and press Space. Paste keeps the original text.

| Prefix | Block |
| --- | --- |
| `#`, `##`, `###` | Heading |
| `-`, `+`, `*` or `1.`, `1)` | Bulleted or numbered list |
| `[]`, `[ ]`, `[x]` | Unchecked or checked task |
| `>`, `>>`, `>> #` | Quote, toggle or toggle heading |
| `[!note]`, `[!tip]`, `[!warning]` | Callout |
| `---`, `___`, `***` | Divider |
| `~~~rust` or three backticks followed by an optional language | Code |

Dividers and code fences also accept Enter. Type `**bold**`, `*italic*`, `~~strike~~`, text between backticks, or `[label](https://example.org)` for inline formatting. Underscores work for emphasis too. Ctrl+Z undoes a conversion.

### Images and attachments

Use `/image` for an inline PNG, JPEG or WebP image, or `/file` to attach a file. Paste a screenshot with Ctrl+V or drag local files onto a page. A blue line marks the insertion point. Supported images dropped from the file manager appear inline. The workspace and its backups contain the original files.

Click an image for a larger preview. Drag its right edge to resize it or double-click the grip to reset the width. Click **Add a caption** below an image or file to describe it. Right-click the block or use **⋯** to replace, save or remove it. Replacing an image keeps its caption and width.

Click a file to open a temporary copy in the desktop viewer. External edits stay in that copy. Use **Save as…** to keep a separate file and **Replace…** to update the copy in Parchment.

Each file can be up to 64 MiB. A single drop can include up to 32 files totaling up to 128 MiB. Clipboard images are saved as PNG and limited to 16 megapixels.

### Blocks

Type `/` and part of a block name. The menu matches initials, skipped letters and small typos. For example, `/h3` lists **Heading 3** and **Toggle heading 3**. Use the arrow keys to select a result and Enter to insert it.

- Type `/code` for a multiline code block. The language menu starts on **Auto**. Search by language, file extension, or alias, then press Enter to select. Choose **Plain text** to disable highlighting. Enter continues the code, Tab and Shift+Tab change indentation, and Ctrl+Enter returns to writing below the block. Use the copy icon to copy the code.
- Use `/quote` for a quotation. Shift+Enter extends the quote by a line. Enter starts a paragraph below it.
- Use `/toggle` for a collapsible section, or choose **Toggle heading 1**, **2**, or **3** for a section that also appears in the table of contents. Enter creates a nested block. Click the chevron or use Ctrl+Enter to fold or expand the section.
- Use `/progress` for a live progress bar. In **Checklist** mode, choose **Add task** or press Enter to begin a nested checklist. **Manual** lets you enter a value and target. **Database** follows the filters of a saved view. Count records or sum a numeric field toward a target, or show the fraction of records with a checked box or a particular status. Switching modes keeps your nested tasks.
- Use `/link to page` to search for an existing page and insert a link. The page stays in its original location.
- Use `/callout` for a note, tip, or warning. Click its icon to choose a preset, custom icon or background color. Press Enter in the title to write inside the callout. Nested blocks share its background. Use Ctrl+Enter in the title or **Continue below** in the icon menu to leave the callout.
- Paste a single HTTP or HTTPS URL in an empty text block and choose **Create bookmark** for a link preview. **Keep text** or Escape leaves the URL as text without fetching anything. You can also type `/bookmark` and enter a URL.
  - Parchment loads the title, description, site name, favicon and preview image when you create a bookmark, confirm a changed address, or request a preview or refresh. It prefers [Open Graph](https://ogp.me/) metadata and falls back to Twitter Card tags or HTML.
  - Click the card to open its address. Click the pencil to edit, then press Enter or click the checkmark to accept. Escape cancels the edit. The previous preview stays visible until the replacement arrives. If the fetch fails, the card is marked **Previous preview** and you can retry. Reopening the workspace uses saved previews offline.
- Use `/toc` for a table of contents. It follows the page's headings and reveals folded sections when you jump to them.

Highlighting runs locally with 193 bundled [syntax definitions](assets/syntax/ACKNOWLEDGEMENTS.txt), including TypeScript and TSX, Nix, Kotlin, Swift, TOML, and GDScript. Blocks over 32 KiB or with a line longer than 2,048 bytes remain editable in plain text.

### Layout and linked content

| Command | Use |
| --- | --- |
| `/simple table` | Edit a grid, resize columns by dragging, format cells, and merge or split cells. Splitting restores the original cell values. |
| `/columns` | Write in up to four columns. Drag a divider to change widths or double-click it to reset them. |
| `/tabs` | Keep up to twelve switchable sections in one block. Use the sliders button to rename, reorder or remove empty panels. |
| `/synced` | Give a shared text block a name. In another synced block, use the linked count to connect it to the first one. Edits propagate to all linked copies. Detach a copy to edit it independently. |
| `/footnotes` | Insert a footnote list. Place the cursor in text anywhere above or below the list, then click **Add footnote** in the list. With text selected, the number goes after the selection. You can also use **Add footnote** in the formatting bar. Immediately after inserting a list, the first reference defaults to the preceding text block. Hover over a number to read the note or click its number in the list to jump back. Drag the list by its block handle to move it. Notes follow the order of their references. |
| `/subpage index` | Browse child pages as a list, cards or a tree. |
| `/backlinks` | See where other pages link here and jump to each reference. |
| `/query` | Pick a quick filter, choose **Workspace search** for the same expressions as Ctrl+K, or select a saved search. Edits to a saved search also update the block. Open a result to jump to its source or check off a task in place. |
| `/comparison` or `/record comparison` | Choose two or more records from one database. Click **+** to change the selection or order. **Differences only** hides matching properties. Green marks a unique lowest number. Click a cover or title to open the record. |
| `/action button` | Run a sequence of steps to create a record, apply a template, insert its contents or change properties. The entire sequence is undone together. |

Columns and tabbed sections contain ordinary blocks, including other layouts up to three levels deep. Their contents are included in search, copies and backups.

### Calculation and visual tools

| Command | Use |
| --- | --- |
| `/equation` | Click an equation to edit its LaTeX source with a live preview. The native renderer supports a subset of LaTeX, including fractions, roots and scripts. |
| `/calculator` | Enter one expression per line. Assign a variable with `price = 120`, use `ans` for the previous result or `$1` for line one. |
| `/diff` | Compare two versions of text or code in a single view or side by side. |
| `/json` | Paste or edit JSON in **Source**. Validation errors show the line and column. Switch to **Tree** to expand objects and arrays or copy a value or its JSONPath. The search icon finds keys and values, including inside folded branches. Press Escape in the search field to restore the previous folds. |
| `/drawing canvas` | Draw freehand or add shapes, arrows and labels over an optional image. |
| `/timer` | Choose stopwatch, countdown or Pomodoro mode. Running timers count time with the notebook closed. Completed intervals are recorded when the block is displayed, if history is enabled. |
| `/countdown` | Name an event, choose a date and optionally enter a local time. A blank time means midnight. **Apply** starts a live count of days, hours and minutes. After the target passes, the block shows elapsed time. |
| `/quick log` | Type an entry and press Enter or click the arrow in the input. The timeline groups entries by day and marks the latest entry in blue. Use **⋯** to copy, edit or delete an entry. Editing keeps the original timestamp. |

Countdown targets keep the same instant when you travel. Quick log entries retain the time and UTC offset at which you wrote them. Both work offline. A countdown is a visual indicator and does not schedule a notification.

### QR codes

Insert `/qr` and enter text, a URL or a number. Generation stays on this device. **Done** leaves a scannable image on the page. Click or tap the QR code to enlarge it for scanning. Hover over the block or tap beside the code to reveal **Edit**, copy and PNG download controls.

- **Code** accepts up to 256 UTF-8 bytes at every correction level. Set the width from 128 to 4096 pixels, the quiet zone from 0 to 12 modules and correction to Auto, L, M, Q or H. Auto uses L for plain codes and H with a logo.
- **Cells** offers square, rounded, circle, diamond, triangle, hexagon, star, image and custom SVG path shapes. Set the gap, foreground and cell border or use a local image. Paste path data and set the viewBox for a custom shape. Rounded cells join by default at zero gap. Choose **Per cell** to round each individually.
- **Frame** sets background, border color, width and corner radius.
- **Logo** places a local image at the center. Adjust its size, padding, corner radius and background. The generator reserves whole cells and increases the QR version when needed to keep control patterns clear.

Gap, border and rounding limits follow the current cell size and available margin. A logo including its padding can occupy up to 18% of the output width. Cell images and logos are saved in the workspace. Markdown, PDF and print output include the finished image. Scan customized codes before sharing, especially with unusual shapes, large logos or low contrast.

### Documents and media

- `/pdf viewer` opens a local PDF in a scrollable reading area. Change pages and zoom directly above the document. Highlights and notes live in the workspace alongside the original document.
- `/pdf excerpt` lets you link a PDF already in the workspace or choose a local file. Choose a page, drag a rectangle and click **Apply**. You can also choose **⋯ → Create excerpt…** in a PDF viewer. Click the clipping to enlarge it, **Adjust crop** to change it or **Open in PDF** to return to that page. Right-click the filename to save the original PDF.
- `/image comparison` takes two images. Drag the divider to compare them, then zoom in and drag either side to pan both images together.
- `/gallery` lets you mix photos, animated GIF, PNG and WebP images, and MP4, MOV, WebM and MKV videos. Choose files or drop them onto the gallery. Switch between **Grid**, **Carousel** and **Masonry**. Choose **Edit** to add captions, drag thumbnails to reorder them or use the arrows. Click an item to open the full-window viewer. Left and Right move between items and Escape closes the viewer.

PDF excerpts can share an original from a viewer, file block or another excerpt that holds the PDF. Linked excerpts follow the source and its highlights. Trashing the source hides the clipping until you restore it. The source page and compared records list their references under backlinks.

The gallery keeps the originals in your workspace. On Linux, FFmpeg provides muted video previews when it supports the codec. Use **Open in video player** for sound or when a preview is unavailable. Windows and Android use the system player for videos.

Markdown export writes record comparisons as tables, PDF excerpts as cropped images and gallery images with their captions. Videos and images over the embedding limit appear as filenames and captions. The JSON inspector exports a fenced JSON code block, and date and log entries export as readable text.

The Nix package and development environment provide Poppler for local PDF rendering and FFmpeg for video previews.

### Icons and covers

Open **Icon** in the page menu or right-click a sidebar item. Click an existing title icon or a table row's icon to change it directly. Search the bundled Emoji and Lucide libraries by name or choose a local image. Right-click a Lucide icon in the picker to choose one of 12 colors. **Default color** restores the theme tint and **Default icon** resets the icon itself.

Use **Cover → Choose image…** to add a cover. Hover over the cover to see the file button, then click anywhere on the image to replace it. Parchment uses the desktop file chooser and offers a path field if it is unavailable. PNG, JPEG, and WebP files up to 32 MiB are supported. The workspace stores the original cover and a thumbnail of each custom icon.

The [icon credits and licenses](assets/icon-catalog/NOTICE.txt) cover Lucide, the jdecked community fork of Twemoji and Unicode data. The picker contains 3,953 emoji from Twemoji 17.0.3. Page and database icons store the Unicode sequence. Parchment renders the [bundled SVGs](assets/twemoji/README.md) offline at the current display scale on Linux, Windows and Android. A saved icon outside the bundled set falls back to the default page or database icon.

## Organizing your workspace

Click the star on a page, database or record to add it to **Favorites** in the sidebar. Click the star again to remove the shortcut. The original stays in place.

Choose **Duplicate** from **⋯** or the sidebar context menu. Page copies include their nested pages, attachments and databases. Record copies appear in the same database. When copying a database, choose **With records** or **Structure only**. Copies get independent views, formulas and properties. Links within a copy follow the copied items. Links to other databases keep their original targets.

### Templates

Choose **Save as template…** from a page or database menu, or **Record options → Save as template…** for a record. A database template starts with the structure only unless you select **Include existing records**. Editing the original later leaves the snapshot unchanged.

Open **Templates** in the sidebar. **Built-in** includes Daily journal and Blank page. Clicking either makes an independent page without claiming a date in Journal. **Saved** contains your reusable pages, records and databases. Click an entry to create a copy, or use its menu to rename or delete a saved template.

The **Daily default** badge marks the template Today uses for new daily notes. Use **Set as daily default** in a page template’s menu to change it. This shares the setting with Today’s calendar. Existing daily notes stay unchanged.

**Subpage from template…** creates a nested copy. In a database, the arrow next to **New** lists that database’s record templates. The new record gets a blank title and the saved properties and notes. Equality filters on the current view take precedence over saved property values. If the template no longer fits the database schema, save a new one from a current record.

### Trash

Use **Move to Trash** to hide a page, record or database. Click the title of a page or record in **Trash** to read it. The banner lets you restore it or request permanent deletion. **Restore** brings back its contents and favorite shortcuts. Restoring a database keeps previously trashed records in Trash. **Delete forever** and **Empty Trash…** ask for confirmation before removing items. Remove or change incoming relation properties before permanently deleting a database they refer to.

## Databases

Pages and databases share the sidebar. Use **+** and choose **New database**, then add a record. Open its title to write notes and edit properties beside the database. In a narrow window, the record fills the workspace and its close button returns to the database. Use the buttons at the top of the record to open it in a new tab, open it as a full page, or close it. Drag the edge of either panel to change its width.

Right-click a database in the sidebar to change its icon or move it under a page. Use the top-right pane button to hide or reopen the record. The adjacent menu includes **Record options** while a record is open.

Use **+** beside the view tabs to add a Table, Board, List, Calendar, Gallery, Timeline, Chart, Form, Pivot table or Heatmap. The dropdown beside the tabs lists views that do not fit. In a narrow pane, open the current view menu and choose **Add view**.

Right-click a view tab and choose **Delete view…** to remove it while keeping all records. The confirmation names the remaining view that will replace its embeds on pages and in templates. Every database keeps at least one view.

Click **Visible properties**, the columns icon between Filter and Sort, to choose and order the properties for this view. The example Projects views initially show Status, Spent, and Left. Turn on **Budget** here to see the amount used to calculate Left. **Show on record pages** controls the separate record editor. Click the current view tab to change the layout or toggle **Show page icons**. The table title column menu has the same icon switch.

In a table, click a page name to open the record. Click its icon or another field to edit it in place. Use Escape to cancel a text edit.

Click a Formula or Rollup cell in the table, or click its property row in an open record, even when it shows **—**. Edit the calculation and choose **Apply** to recalculate the entire column. Escape dismisses the editor without applying changes.

Drag a header to move its column or drag the right edge to resize it. Double-click a divider to restore automatic widths. Click **+** at the end of the header row to add a column. Click or right-click a header to rename it or change its type. Drag the handle on a Select or Multi-select option to reorder it. Click the swatch to change its color. The **⋯** menu contains **Archive property** and **Delete column**. The required title column can be renamed, moved, and resized. Each view keeps its own title label, order, and widths. Other property changes affect the database across views.

Review the conversion preview before confirming a type change. If a formula or rollup depends on the property, Parchment identifies which calculation to edit first. Deleting a column removes its values. Use the view's visible properties to hide a column without deleting it.

List places the visible properties immediately after each page name. Gallery displays cards with page covers and properties. Click a card to open the record.

Timeline uses a Date property. Click a day heading to add a record. Drag the middle of a bar to move the entire interval, drag either end to resize it, or right-click to clear its date. **Color by** uses the colors of a Select property. Lighter repeat bars open the same record. Move or resize the original bar to adjust the series.

Choose **Dependencies** to create or select a relation to this database. Drag from the dot on a prerequisite to the dependent bar, or right-click a record's bar to edit its prerequisites. A red connection flags a scheduling conflict. Linked records keep their own dates until you reschedule them.

In Chart, choose bar, line or pie. Group by a Select property or by date, then count the records or choose the sum, average, minimum or maximum of a numeric field. Filters and search apply before aggregation. Click a bar, point, slice or legend row to see the source records. Pie charts require nonnegative values.

In Table or List, click the active view tab and choose **Group by** to make collapsible sections from a Select property. The **+** on a section creates a record with that value. In Board, choose **Subgroup by** for a second Select field. Dropping a card into a different subgroup updates both fields.

Click a board card to open its record. Drag anywhere on the card to reorder it or place it in another column. Drag a column header to rearrange the columns. Hold the pointer near the board edge while dragging to scroll. The add action in each column creates a record with that column's value.

Each board remembers its order for each grouping property. Moving a card switches to manual order. Use **Sort → Sort rules** to go back to the saved sorting. To set a column color, open **Properties**, expand the Select property, and choose a color next to the option. The same color appears in the table and record picker.

### Record layout and sub-items

Open **Record layout** in a database or record menu to adjust property order, visibility, empty fields, related records and one or two columns. **Apply** updates all records in this database. Narrow panes use a single column. These choices are independent of the properties shown in each saved view.

Use **Add sub-item** on a record page or right-click a name in a table. **Set parent** and **Change parent** let you nest an existing record or return it to the top level. Tables and lists keep sorted siblings together and let you collapse a branch. Filtering out a parent or grouping it separately leaves matching children visible. Moving a parent to Trash keeps the sub-items available.

### Forms and reports

- **Form** shows the visible editable properties in view order. Fill in a draft and click **Create record**. Cancel discards the draft. The view settings can require a name and open the new record after submission.
- **Pivot table** groups by row and column properties. Dates are grouped by month. Click a cell or total to see the contributing records.
- **Heatmap** displays a year of activity for a date property. Ranges and recurring dates count on each active day. Click a day to inspect its records.

Both reports respect the current filters and record search. Choose a count, sum, average, minimum or maximum. Averages use the individual records, including for totals.

For **Table** or **List**, click the active tab and expand **Conditional formatting**. Add a condition and a color. In a table, choose an entire row or a specific column. The first matching rule for each target wins. These rules leave filtering and saved values unchanged.

### Automations

Open the database menu **⋯ → Automations** or right-click the database in the sidebar. Choose **New automation** and name the rule. Rules belong to the database, so they apply across views. You can pause, edit or delete them in **Rules**.

- **When** runs on a new record, a change to an editable property, a date property coming due, or a local schedule.
- **Only if** checks all of the selected conditions against the record. A scheduled rule without conditions runs once. Adding conditions runs it once per matching record.
- **Then** can set or clear a property on the triggering record, create a record, or create one from a saved record template. In text and record titles, `{{title}}` inserts the triggering title and `{{date}}` inserts the local date. The title is empty for schedules without a record.

For a weekly review, save a record as a template, choose a weekly schedule, leave conditions empty, and add **Create from template**. For a completed task, choose a change to Status, require Status to be Done and set the desired property.

Parchment checks the clock each minute while running. Dates with no time use 09:00. Reopening catches up on the latest missed occurrence since the rule was enabled. Each run applies its actions together. Changes made by those actions do not recursively trigger more rules in the same edit. **History** shows successes and failures for this database from the latest 200 runs in the workspace. Undoing a scheduled change keeps its execution recorded.

### Dates and reminders

Click a Date cell to set a date, optional end date and times, daily, weekly, monthly or yearly repetition, and an optional final repeat date. Choose a reminder at the start or in advance. All-day reminders use 09:00 local time. Parchment catches up on launch and can send [desktop reminders](#daily-notes-capture-and-tasks) while closed. Click an alert to open the record. If several repeats have passed, the latest due occurrence is shown.

In Calendar, pick a Date property and switch between **Month**, **Week** and **Day**. Drag a record to reschedule it, keeping its time and duration. Repeated dates share one record, so dragging an occurrence shifts the whole series. **Color by** uses a Select property's option colors. Records without a date appear under **Unscheduled**.

### Filters and properties

Open a **Text** or **AI summary** column menu to enable **Wrap text**. The preference applies to the property across views. Table rows grow to fit wrapped content. In a wrapped Text field, Shift+Enter adds a new line and Enter accepts the edit.

Open **Filter** or **Sort** beside the view tabs and pick a field. Applied rules appear below the tabs and turn the corresponding toolbar icon blue. Click a rule to edit it. Use **Add group** to nest rules. Match all conditions in a group for AND, or any condition for OR. For example, match an open status and a group containing either a high priority or a due date this week. Relative windows include overlapping intervals and recurring occurrences. The next or past N days include today. Sorts apply in the numbered order shown.

Click the active view tab to choose visible properties or change the layout. Right-click a view tab to reorder it. Use **Properties** to select currency symbols for numeric fields or hide fields on record pages. Use a Multi-select property for several tags on one record, or a URL property to store and open an HTTP or HTTPS link.

Choose **Files** to attach local files to a record. Click the cell to add, open, save or remove files. The original bytes are stored in SQLite and travel with backups and templates. The limit is 64 MiB per file. Spreadsheet paste skips Files and automatic columns.

**Created time**, **Last edited time** and **Auto ID** are read-only. IDs are assigned per database. Duplicating a record gives the copy a new ID. For records created before Parchment tracked metadata, timestamps start when tracking is initialized.

To link records, open **Properties**, choose **Add property** and **Relation**, then pick the target database. A relation can hold several records. Search the picker and use **+** to link a record or **×** to unlink one. **Clear all** removes all links in that field. Open a linked record or follow its backlinks from the record page.

Open a relation property's **Two-way** menu to create a reverse property or pair an existing column pointing back to this database. Pairing combines the existing links. Changes to either column update the other. **Disconnect properties** keeps both sets of values and stops mirroring edits.

### Formulas and rollups

Start typing a property or function name to see completions. Type `[` for properties or press Ctrl+Space to request suggestions. Select with ↑ or ↓ and accept with Enter or Tab. Escape dismisses the suggestions. Formula errors are shown while editing, with the location marked when available.

Add a **Formula** property, enter an expression and choose **Apply**. Results can be numbers, text, dates or checkboxes. References follow renamed properties. A conditional evaluates only its selected branch. Use `coalesce` to supply a fallback for missing data.

| Example | Result |
| --- | --- |
| `[Quantity] * [Unit price]` | Total cost |
| `if([Spent] > [Budget], "Over budget", "Within budget")` | A label based on two amounts |
| `concat(upper([Status]), " · ", title())` | A status and record name |
| `dateAdd([Due], 2, "weeks")` | A date two weeks after the due date |
| `formatDate(today(), "%Y-%m-%d")` | Today's local date as text |
| `[Due] < today() && [Status] != "Done"` | Whether an unfinished item is overdue |

Formula date operations use the start day. Other functions include `abs`, `round`, `min`, `max`, `empty`, `number`, `text`, `lower`, `trim`, `length`, `contains`, `startsWith`, `endsWith`, `replace`, `substring`, `date`, `dateSubtract`, `dateBetween`, `year`, `month`, `day` and `weekday`.

Add a **Rollup** property to summarize records linked through a Relation. Pick the relation and operation, then select **Apply**. You can count linked records, count filled values of a property, or calculate a sum, average, minimum, or maximum of a numeric property. Rollups skip records in Trash. Formulas and rollups can feed other calculations, and invalid or circular calculations display an error.

Use **Search records** to narrow the current view by title or property value. In a table, click the last row above **New record** under any column to choose a count of filled or empty values. Numeric columns also offer sum, average, minimum, and maximum. Each cell starts blank. Choose **None** to clear a calculation. Summaries use the records that match the view's filters and search.

On an ordinary page, choose **Database view** in the slash menu and select a saved view. Edits to shared records appear in every view that matches.

### Bulk edits and spreadsheet shortcuts

Use the checkboxes at the left of a table to select records. Shift-click a checkbox to include a range. The header checkbox selects all records matching this view's filters and search, including rows off screen. The action bar replaces **New record** while a selection is active.

Choose **Edit** to set or clear a property across the selected records, including properties hidden in this view. For tags and relations, **Apply** replaces the entire set. **Duplicate** copies each record and its contents. **Trash** asks for confirmation and moves the records to the workspace Trash.

Drag across cells to select a rectangle, or choose **Select cells** and click a starting cell. Shift-click or hold Shift with the arrow keys to extend it. Escape or **×** returns to ordinary inline editing.

| Shortcut | Selected cells | Selected records |
| --- | --- | --- |
| Ctrl+A | Select the visible table | Select all matching records |
| Ctrl+C | Copy the rectangle | Copy visible fields in table order |
| Ctrl+X | Copy and clear editable values | — |
| Ctrl+V | Paste spreadsheet values | — |
| Ctrl+D | Fill down from the top selected row | Duplicate records |
| Delete | Clear editable values | Confirm moving records to Trash |
| Ctrl+Z | Undo the whole edit | Undo the whole edit |

Paste tab-separated cells with one row per line. A single starting cell lets the paste spread right and down, creating records if needed. To create only new records, use **Paste records** below the table. In a selected rectangle, a smaller clipboard pattern repeats if it fits evenly. Sorts and filters still apply after the edit.

Paste dates as `YYYY-MM-DD`, checkboxes as `TRUE` or `FALSE`, and choices or related records by name. Separate multiple names with commas. Empty cells clear values. Formula and rollup columns keep their places in copied data and skip writes. If a value is invalid, a name is ambiguous, or the data does not fit, the paste leaves the table unchanged. Each spreadsheet operation supports up to 100,000 cells and 16 MiB of data.

## Import, export and printing

Use **+** beside Workspace or **Settings → Workspace** to import a local file. Each import creates a separate page or database and opens it. Ctrl+Z removes the import in one step. These commands are also available in the command palette.

### Markdown

Choose **Import Markdown** for a UTF-8 file up to 32 MiB. A leading level-one heading supplies the page title. Otherwise the filename supplies it. The importer handles formatted text, links, nested lists, tasks, quotes, callouts, fenced code, tables and footnotes. It can read supported images embedded in the Markdown. It never follows references to other files or downloads remote images.

Choose **Page menu → Export → Export Markdown** to save the page as a single file. The export embeds PNG, JPEG and WebP images within a 16 MiB image budget, falling back to filenames and captions for large images and other attachments. Interactive blocks are represented as text or links where possible. Markdown preserves only a subset of native formatting and behavior.

### CSV

Choose **Import CSV** for a UTF-8 file with a header row. Parchment accepts commas, semicolons and tabs, including quoted fields with embedded line breaks. A **Name** or **Title** column supplies record titles, with the first column as the fallback. Parchment infers numbers, checkboxes, ISO dates and web addresses when every nonempty value in the column agrees. Mixed values and identifiers with leading zeros stay as text. Limits are 16 MiB, 100,000 records, 1,024 columns and one million cells.

Choose **Database menu → Export**. **Current view as CSV** uses the saved filters, sorting and visible columns. **Entire database as CSV** includes hidden columns and ignores view filters. Both skip archived properties and records in Trash. CSV contains calculated results, relation labels and filenames. Formula-like text gets a leading apostrophe for spreadsheet safety.

### PDF and printing

Use **Export → Export PDF** on a page or **Export → Current view as PDF** on a database. On Linux, the A4 layout includes folded sections and nested tabs, print-friendly text, code, local images and page numbers. Record pages include visible properties. Database views print as tables using their saved filters, sorting and visible columns. Interactive widgets use printable text or attachment names where possible.

Press **Ctrl+P** to open the desktop print dialog for the active page, record or database view. Linux uses an XDG print portal and can export files without a printer. Windows uses the system print dialog and requires **Microsoft Print to PDF** for PDF export. Windows and Android print and export a text-only snapshot. PDF viewing and text search on Windows work independently of the printer.

## Page history

Open **Page history** from the page menu, record options or command palette. Choose **Save version**, optionally enter a name, then click **Save**. Select an entry in the version list to preview the page with formatted headings and checklists. Use **Changes** or **Side by side** to compare its text with the current page.

Parchment records the previous state on the first saved content change in a five-minute interval and when the top-level block count decreases. It retains the latest 100 automatic versions per page. Manually saved versions and pre-restore versions remain available until the page is permanently deleted. History lives in the same SQLite file as the page. Identical file contents are shared between versions.

Choose **Restore version…** and confirm to restore the title, icon, cover and blocks. Unlock a locked page first. The current page is saved as **Before restore**, and Ctrl+Z can undo the restoration. The page keeps its location and database fields. Subpages moved elsewhere become links, and live databases and synced blocks keep their current contents.

## Workspace security

New workspaces start without a password. In **Settings → Security**, choose **Set password**, **Change password** or **Remove password** for the copy on this device. Other linked devices keep their own passwords and lock settings. Changing the local password settings keeps the workspace paired and preserves your background sync preference.

Use a long, unique passphrase and keep it somewhere safe. There is no password reset. Parchment uses [SQLCipher 4](https://www.zetetic.net/sqlcipher/sqlcipher-api/) to encrypt the SQLite file, including page history, attachments and search indexes. Password changes and removal require the current password. Close any other instance using the same file and allow enough free space for a second copy of the file during conversion.

Use **Lock workspace** between **Templates** and **Trash** in the sidebar, or press **Ctrl+Shift+L**, to save and lock an encrypted workspace. The default idle timeout is five minutes. Choose one, five, fifteen, thirty or sixty minutes, or **Never**, in Security. This preference applies to encrypted workspaces on this device. Opening a locked workspace for quick capture also requires unlocking. After the first unlock, **Settings → Notifications → Notify while locked** is on by default. Locking keeps reminder schedules in memory until you unlock or close the app. The lock screen shows the pending count and desktop notifications show how many new reminders are due. Unlock to see titles and manage reminders. Encrypted workspaces never use the separate reminder helper. Restarting the app requires another unlock to resume reminders.

On desktop and Android, choose **Switch workspace** on the lock screen to open another workspace on this device. The original stays locked. If the destination is protected, unlock it with its own credentials. Cancel to go back to the list, then close the list to return to the original lock screen. If saving failed or Quick Capture has an unfinished draft, unlock and save or finish your draft first.

After setting a password, you can add either or both quick unlock methods on this device.

- **PIN** accepts exactly six digits, including leading zeros. Entering the sixth digit of **New PIN** moves focus to the first box of **Confirm PIN**. Enter the same PIN again and choose **Set PIN**. Parchment combines the PIN with a random secret protected by the Linux Secret Service keyring, Windows DPAPI or Android Keystore. Repeated mistakes trigger a retry delay. Someone with access to the unlocked keyring and local settings could guess a short PIN offline.
- **Security key** uses a dedicated FIDO2 credential with [hmac-secret](https://developers.yubico.com/libfido2/Manuals/fido_assert_set_hmac_salt.html) and ES256 support, available on compatible YubiKeys. Connect one key, enter its own FIDO2 PIN if configured and touch it when it flashes. Registration can require two touches. Unlocking requires a touch and the device PIN if used at registration.

The password works independently of these shortcuts. Local settings hold encrypted copies of the workspace key. Quick unlock applies to copies sharing the same encryption salt, including backups on this computer. Changing or removing the workspace password resets local quick unlock. Use the password from the time of the backup to open an older copy.

Type or paste all six digits on the lock screen to start unlocking immediately. If you previously used a four-digit PIN, choose **Use password**, then open **Settings → Security** and choose **Change…** next to **PIN** to replace it.

If a security key is also registered, leave the PIN blank and press Enter or **Unlock** to use it. With only a security key, choose **Unlock** directly. The key may then request its own PIN. **Use password** is always available with quick unlock.

New backups and saved workspace copies retain the source file’s encryption. Enabling a password leaves previous copies, filesystem snapshots, and separate exports unchanged. Markdown, CSV, PDF and files opened in external programs can contain plaintext. Workspace encryption does not protect an unlocked desktop, clipboard, process memory or files recovered from free disk space.

## Backup and restore

Use **Switch workspace → Import workspace…** to bring an external workspace into Parchment. Choose **Import copy** to open a new managed copy and leave the source file unchanged.

Use **Settings → Workspace → Back up workspace** to save to a new SQLite file. Click the suggested filename to choose a different destination. **Restore backup** checks the source before opening its contents in a new workspace file. Keep the backup somewhere you can access independently of the original workspace.

During development, Parchment supports a single workspace layout and LAN protocol. Workspace files and backups from earlier builds may be incompatible. Opening or restoring a workspace never upgrades it.

## Large workspaces

Parchment keeps text and structured workspace data in memory. Covers and attachment payloads stored in SQLite load on demand. The reader caches up to 128 payloads or 32 MiB, whichever comes first. Recently imported files, open previews, undo history and active operations can use additional memory.

The sidebar, board, gallery and table build controls for the visible area. Database views reuse row order, filters, computed values, wrapped row heights, totals and board layouts across repaints. Individual cell edits refresh affected rows and dependent formulas. Tables, lists and galleries evaluate display formulas and rollups as records come into view. A filter, sort, search, summary or clipboard selection can still require values from offscreen records. Boards use populated fields to determine card heights.

Long pages defer text layout below the viewport. Long chats skip offscreen messages once their sizes are known. Ctrl+K reuses its title, visibility and property indexes across searches within an open workspace. Link previews prepare block excerpts on demand, and a scoped PDF search only queues text extraction for documents in scope. The desktop reminder helper reads a smaller snapshot without covers or file contents.

Undo keeps changed pages, database settings and affected rows. A change to a very large page, an import or a bulk edit can still use significant memory. Autosave uses one background writer. Ordinary text saves update the saved page in place when no other reader holds the old revision. Edits made during a save accumulate for the next transaction. Closing, locking and switching workspaces wait for outstanding saves. Each transaction checks the stored revision to prevent overwriting another writer's changes.

LAN sync queues routine writes in the background. A checkpoint lets an unchanged workspace reopen without replaying its full history. Parchment still verifies signed entries and replays the journal if the checkpoint is missing or invalid. New changes append to the local journal, and devices still exchange missing changes with peers that have been offline.

Illustrated themes share one 30 Hz clock across visible panes. Each pane reuses its last animation frame and stationary geometry between ticks. Fully clipped panes schedule no animation work. On compatible OpenGL and OpenGL ES renderers, a vertex shader animates water, including Lagoon’s surf, and the aurora. The CPU fallback skips grid sections outside the visible crop.

## Development

Parchment is a Cargo workspace. The root package is the default desktop application.

The Linux Nix package uses Crane to cache Rust dependencies separately from the workspace. Editing application code reuses that cache. Changes to the patched `vendor/smithay-clipboard` sources rebuild it. The package runs the workspace tests in release mode and installs both `parchment` and `parchmentd`.

| Crate | Responsibilities |
|---|---|
| `parchment-core` | Page, block and database models, formulas, automations, search, SQLite storage and SQLCipher encryption |
| `parchment-sync` | Peer membership, transport, signed change journal, conflict resolution and background handoff |
| `parchment` | Shared editor, native integrations, rendering, quick unlock and desktop MCP |
| `parchmentd` | Command-line entry point for the headless sync process |

Both binaries use the same sync engine. The editor supplies a callback that wakes its UI when a request arrives. The daemon depends only on `parchment-sync`, which uses `parchment-core`. Persisted widget state lives in core, while drawing and input handling live in the desktop package.

`cargo run --locked` starts the desktop app. To run the daemon directly in a separate terminal, use `cargo run --locked -p parchmentd`. To build it independently, use `cargo build --locked -p parchmentd`.

```sh
devenv shell
cargo run --locked
cargo test --workspace --locked
python3 tools/collect-rust-licenses.py --check
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
nix build path:.
nix build --no-link path:.#checks.x86_64-linux.modules
```

Parchment embeds Inter, Ubuntu Light and Hack directly. Their font files and notices live in `assets/fonts`. After changing Rust dependencies, run `python3 tools/collect-rust-licenses.py` with the locked sources available locally. It refreshes the offline notices for the Linux build, including build dependencies. The inventory shows the selected terms. The generator selects MIT when offered as an alternative to Apache 2.0, the Unlicense or BSD-3-Clause. It selects Apache 2.0 for moxcms, pxfm, ryu and self_cell and retains additional required notices. Review new upstream license and attribution files before distributing the package.

For the Android license inventory, use `python3 tools/collect-rust-licenses.py --android`. Append `--check` to verify both ABI inventories against the locked dependencies.

## License

Parchment is available under the [MIT License](LICENSE). Third-party components
retain their own terms. See **Settings → OSS licenses** for their notices.

On Linux, Parchment uses GLib, GObject, GIO, Pango, PangoCairo, Cairo,
cairo-gobject and the GNU C Library under the GNU Lesser General Public
License. See **Settings → OSS licenses → Linux shared libraries** for
copyright notices and the [full license](assets/licenses/linux/LGPL-2.1.txt).
The [native library notices](assets/licenses/linux/) are also installed in
`share/licenses/parchment` for Nix and `/usr/share/doc/parchment/licenses`
for DEB and RPM packages.

## Roadmap

Workspace encryption (item 8), [LAN synchronization](#lan-synchronization) (item 9) and [Boolean and regular expression search](#workspace-search) (item 10) are implemented.

11. **Optional AI** — [implemented](#ai-and-local-mcp).
12. **Mobile interface** — [implemented](#small-screens-and-touch).
13. **Android support** — [implemented](#android).
14. **Windows support** — [implemented for Windows 11 x64](#windows).
15. **Release preparation** — [GitHub Actions](docs/releases.md#build-and-verify) publishes DEBs, RPMs, a Windows x64 installer and a signed Android APK together in one immutable release per version. Accessibility qualification remains open.

## Desktop settings checks

Use Ctrl+Page Up and Ctrl+Page Down to cycle through visible settings
categories when focus is outside text fields and popups.

On Linux, run the Appearance page regression test in light and dark mode
at 100% and 150% scaling with bundled fonts and animations disabled.

```sh
cargo test --locked -p parchment --lib --features visual-tests settings_visual_matrix
```

On NixOS, run this inside `devenv shell`. For intentional visual changes,
prefix the command with `OVENLING_UPDATE_GOLDENS=1`, review the four images
in `tests/visual/`, then rerun without the variable.
