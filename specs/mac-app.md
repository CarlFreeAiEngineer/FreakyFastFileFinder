# The macOS app: F4.app

A menu bar icon ("F4" inside a wide magnifying glass) that opens the search window. It is a skin over the service ([service.md](service.md)): all reading and searching is done by the `f4` program stored inside the app. Code: `mac/App.swift` (one file, AppKit, no Xcode project), `mac/Info.plist`, `mac/build.py`.

## Build and install

```
uv run mac/build.py             # builds target/F4.app
uv run mac/build.py --install   # also copies it to /Applications and starts it
```

Needs `cargo` and Apple's command line tools (`swiftc`, `iconutil`, `codesign`). The app draws its own icon (`F4 --icon FILE.png`), and the build sizes and packs it.

## What it does

- **Start:** runs `Contents/Resources/f4 serve` and reads the port from its first line of output. If a service is already running, `f4` prints that one's line and ends; the app then uses it and leaves it running on quit.
- **Loading:** the window says "Loading..." until `/status` reports at least one entry, which is when the first disk has been read (or at once, when a saved index exists). Then the service's search page is shown in a web view.
- **Click the icon:** shows or hides the window under the icon. It hides when you click elsewhere, like Spotlight. Keys are the search page's: arrows, Enter to open, Cmd+Enter to show in Finder, Esc to clear.
- **Right-click the icon:** Start at Login (on or off), Quit.
- **Copy, cut and drag a result** (Dec 12, 2026): Cmd+C or Ctrl+C on a picked result, or Copy in its right-click menu, puts the file itself on the clipboard, so Cmd+V in a Finder folder pastes a copy. Cmd+X (Cut) does the same, and the move is finished in Finder with Option+Cmd+V, Finder's own move-here paste: Finder has no cut, so it cannot be told that a file came from a cut. Dragging a row out copies the file to the folder it is dropped on; with Ctrl, Option or Cmd held at the drop it moves it (Ctrl only once the drag is under way: Ctrl at the press is a right-click). The drag carries a file promise (`NSFilePromiseProvider`), so the folder tells F4 where the file is wanted and F4 copies or moves it itself, adding " 2" to a name already taken; handed the file itself, Finder would decide by disk instead. An app that takes only real files, not promises, will not accept the drag. The page asks for these through a WebKit message (`f4`); in a plain browser Copy gives the path as text and there is no file drag. A drag must start inside a mouse event, so the page marks the row under the pressed mouse and the window (`SearchPanel`) starts the drag on the first move. Copy, cut and the first drag (Finder deciding) were checked by the owner on screen; the promise drag was not yet.
- **Quit:** sends the service Ctrl-C so it saves the index, and ends it by force if it has not gone after 5 seconds.

The index is the same file the command line uses, so `f4 words` in a terminal and the app agree.

## Signing and giving it out

Since 2026-12-12 the build signs with the owner's **Developer ID Application** certificate when it is in the keychain (team Carl Free, `5292DPDC63`, Individual; certificate valid to 2028-01-11), with the hardened runtime and a secure timestamp. macOS then keeps the app's permissions across rebuilds. Without the certificate the build falls back to signing for this computer only, and each rebuild may lose Full Disk Access and the folder permissions.

- `uv run mac/build.py --release` builds for Intel and Apple Silicon (one program, `lipo`), signs, sends the app to Apple's notary service, staples the ticket, checks it with `spctl`, and leaves `target/F4-VERSION.zip` to give out. The first submission took over 15 minutes.
- **Where the secrets are** (`~/creds`): the Apple ID `passwords/apple.com/username` and `password`; the certificate and its private key as a base64 `.p12`, `passwords/apple.com/developer-id-p12-base64`, opened with the password the owner chose, `developer-id-p12-password`; the notary app-specific password `passwords/apple.com/notarytool-app-password` (named "F4 notarytool" in the Apple Account).
- **A new Mac:** `base64 -d` the p12 into a file and `security import FILE -k ~/Library/Keychains/login.keychain-db -P <p12 password> -T /usr/bin/codesign`; import Apple's intermediate `https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer`; `security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k <login password> ~/Library/Keychains/login.keychain-db` so codesign never asks; then `xcrun notarytool store-credentials F4-notary --apple-id <Apple ID> --team-id 5292DPDC63 --password <app-specific password>`. The Intel half needs rustup's toolchain with `rustup target add x86_64-apple-darwin`; the build calls rustup's cargo itself, since Homebrew's cargo is usually first on the PATH and has no Intel target.
- **Apple's website** is signed in on the CarlFree desktop in AgentVM (its browser is trusted, so no new codes unless the session ends). Apple asks for a new agreement now and then; the account is locked until someone agrees.
- macOS still asks for access to protected folders (Desktop, Documents, other apps' data) as the first read reaches them. Full Disk Access in System Settings, Privacy & Security, stops the questions and lets it list everything.

## Not done yet

- A key that opens the window from anywhere.
- The window itself has been checked only through the service behind it (Dec 12, 2026): nobody has yet looked at it on a screen in a test.
