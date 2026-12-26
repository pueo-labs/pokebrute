//! The window layout: a one-line header, the game as the largest element,
//! and a companion panel whose content follows the current activity. See
//! the screen plan in DESIGN.md.

slint::slint! {
    #[edition = "1.19"]
    import { Button, ComboBox, LineEdit, Palette, SpinBox } from "std-widgets.slint";

    export global Theme {
        in-out property <color> background: #0e1416;
        in-out property <color> surface: #172124;
        in-out property <color> surface-header: #1c2729;
        in-out property <color> surface-popover: #1c2729;
        in-out property <color> screen-bg: #070b0c;
        in-out property <color> line: #283538;
        in-out property <color> line-dim: #354447;
        in-out property <color> text: #f4f0df;
        in-out property <color> text-body: #c9d3d2;
        in-out property <color> text-dim: #8fa1a2;
        in-out property <color> text-muted: #6f8284;
        in-out property <color> muted: #2a383b;
        in-out property <color> accent: #e5c15b;
        in-out property <color> accent-dim: #3a3219;
        in-out property <color> accent-bright: #f1d98a;
        in-out property <color> info: #6e9fd4;
        in-out property <color> info-dim: #1a2d44;
        in-out property <color> info-bright: #e4f0fb;
        in-out property <color> success: #5cb85c;
        in-out property <color> warning: #e8a65c;
        in-out property <color> error: #d9534f;
    }

    export struct TeamMember { name: string, level: int, hp: int, max-hp: int, note: string }
    export struct StatBar { label: string, value: int, maximum: int }
    export struct TaskOption { title: string, detail: string, available: bool }
    export struct SaveRow { title: string, detail: string }
    // kind: 0 opens, 1 cannot be opened, 2 waits for a recovery to be accepted
    export struct GameCard { title: string, player: string, team: string, when: string, note: string, kind: int, primary: bool, reviewing: bool }
    export struct Ability { name: string, note: string, available: bool }

    component Caption inherits Text {
        color: Theme.text-dim; font-size: 11px; letter-spacing: 1px;
    }

    component Body inherits Text {
        color: Theme.text-body; font-size: 13px; wrap: word-wrap;
    }

    component Meter inherits Rectangle {
        in property <float> fraction;
        in property <color> fill: Theme.text-dim;
        height: 6px; border-radius: 3px; background: Theme.muted;
        Rectangle {
            x: 0; y: 0; height: parent.height; border-radius: 3px; background: root.fill;
            width: parent.width * max(0, min(1, root.fraction));
        }
    }

    component Card inherits Rectangle {
        background: Theme.surface; border-radius: 10px; border-width: 1px; border-color: Theme.line;
    }

    component StatRow inherits HorizontalLayout {
        in property <string> label;
        in property <int> value;
        in property <int> maximum;
        spacing: 8px;
        Text { text: root.label; width: 85px; color: Theme.text-dim; font-size: 11px; vertical-alignment: center; }
        VerticalLayout {
            alignment: center; horizontal-stretch: 1;
            Meter { fraction: root.value / max(1, root.maximum); fill: root.value == root.maximum ? Theme.accent : Theme.text-dim; }
        }
        Text { text: root.value + " / " + root.maximum; width: 52px; color: Theme.text-body; font-size: 12px; horizontal-alignment: right; vertical-alignment: center; }
    }

    export component App inherits Window {
        title: "PokéBrute";
        preferred-width: 1120px; preferred-height: 700px;
        min-width: 900px; min-height: 600px;
        background: Theme.background;
        default-font-size: 14px;

        in property <image> game-image;
        in property <string> game-line: "Starting your session";
        in property <string> save-line;
        in property <bool> save-warning: false;
        in property <string> owner-text: "You";
        // 0 you, 1 co-player, 2 paused, 3 stopped
        in property <int> owner-kind: 0;
        in property <string> speed-text: "1x";
        in property <bool> failed: false;
        in property <bool> recovering: false;
        in property <bool> closing: false;
        in property <bool> close-failed: false;
        in property <bool> show-hint: true;
        in-out property <bool> help-open: false;
        in-out property <bool> details-open: false;
        in property <string> details-text;
        in property <[TeamMember]> team;
        in property <string> team-note: "Your team appears once the game shows it.";

        // play, tasks, search-setup, task, result
        in-out property <string> panel: "play";
        in property <string> activity-title: "Starting";
        in property <string> activity-text;
        in property <bool> progress-visible: false;
        in property <float> progress: 0;
        in property <string> progress-text;
        in property <[string]> facts;
        in property <[StatBar]> stats;
        in property <string> stats-title;
        in property <string> primary-text: "Take control";
        in property <[TaskOption]> tasks;
        in property <[string]> events;
        in-out property <bool> library-open: false;
        in property <[string]> library-dex: ["Reading the saved revisions."];
        in property <[SaveRow]> library-saves;
        in property <[string]> library-cartridge;

        in property <string> theme-name: "Night";
        in property <bool> theme-dark: true;

        in property <bool> shiny-supported: false;
        // False for a game with no task to hand over yet.
        in property <bool> tasks-supported: true;
        in property <bool> choose-starter: false;
        in property <bool> kanto-starters: false;
        in-out property <int> hunt-target: 0;
        in-out property <int> hunt-starter: 0;
        in-out property <int> hunt-budget: 3;
        in-out property <int> hunt-workers: 8;
        in-out property <string> hunt-nickname;

        in property <bool> show-active: false;
        // 0 dot map (first), 1 wall of games
        in-out property <int> show-view: 0;
        // 0 = 12 tiles, 1 = 24 tiles (default), 2 = 48 tiles
        in-out property <int> show-wall-size: 1;
        // 0 idle, 1 hunting, 2 hit/replay, 3 keep card
        in property <int> show-phase: 0;
        in property <image> show-dot-image;
        in property <image> show-wall-image;
        in property <string> show-wall-label;
        in property <string> show-hover-text: "Point at any dot to see which starter and try it was.";
        in property <string> show-replay-badge: "REPLAY";
        in property <string> show-replay-caption;
        in property <bool> show-replay-paused: false;
        in property <string> show-replay-speed: "1x";
        in property <string> show-celebration-title;
        in property <string> show-celebration-subtitle;
        in property <[string]> show-near-misses;
        in property <string> nickname-note: "Leave blank to keep the game's default name.";

        in-out property <bool> flash-limiter-enabled: true;
        in-out property <bool> reduced-motion: false;
        in-out property <bool> clean-capture: false;
        in property <int> flashes-limited: 0;
        in-out property <bool> story-open: false;
        in-out property <bool> fanout-open: false;
        in-out property <bool> fanout-muted: false;
        in property <image> story-image;
        in property <image> fanout-image;
        in property <string> story-summary-text;
        in property <string> fanout-summary-text;
        in property <[string]> fanout-branches;
        in-out property <int> fanout-pick-index: 0;

        callback key-input(int, bool);
        callback takeover-key();
        callback toggle-flash-limiter();
        callback toggle-reduced-motion();
        callback toggle-clean-capture();
        callback toggle-story-view();
        callback toggle-fanout-view();
        callback toggle-fanout-mute();
        callback pick-fanout-winner(int);
        callback open-set-aside-branch();
        callback release-keys();
        callback focus-game();
        callback toggle-pause();
        callback export-save();
        callback open-library();
        callback force-close();
        callback cycle-speed();
        callback cycle-theme();
        callback choose-task(int);
        callback start-hunt();
        callback take-control();
        callback keep-result();
        callback search-more();
        callback later-result();
        callback set-show-view(int);
        callback set-show-wall-size(int);
        callback show-inspect(float, float);
        callback toggle-replay-pause();
        callback cycle-replay-speed();

        focus-game => { game-input.focus(); }
        init => { Palette.color-scheme = root.theme-dark ? ColorScheme.dark : ColorScheme.light; }
        // The widgets take their colours from the palette, so it follows
        // the theme whenever the theme changes, not only at start.
        changed theme-dark => { Palette.color-scheme = root.theme-dark ? ColorScheme.dark : ColorScheme.light; }

        function key-code(text: string) -> int {
            if text == Key.UpArrow { return 64; }
            if text == Key.DownArrow { return 128; }
            if text == Key.LeftArrow { return 32; }
            if text == Key.RightArrow { return 16; }
            if text == "z" || text == "Z" { return 1; }
            if text == "x" || text == "X" { return 2; }
            if text == Key.Return { return 8; }
            if text == " " { return 4; }
            if text == "e" || text == "E" { return 256; }
            if text == "q" || text == "Q" { return 512; }
            return 0;
        }

        more-menu := PopupWindow {
            x: root.width - 276px; y: 64px; width: 260px;
            Rectangle {
                background: Theme.surface-popover; border-radius: 10px; border-width: 1px; border-color: Theme.line-dim;
                VerticalLayout {
                    padding: 8px; spacing: 6px;
                    Button { text: "Theme: " + root.theme-name; clicked => { root.cycle-theme(); } }
                    Button { text: root.flash-limiter-enabled ? "Flash limiter: On" : "Flash limiter: Off"; clicked => { root.toggle-flash-limiter(); } }
                    Button { text: root.reduced-motion ? "Reduced motion: On" : "Reduced motion: Off"; clicked => { root.toggle-reduced-motion(); } }
                    Button { text: root.clean-capture ? "Exit clean 1080p capture" : "Clean 1080p capture"; accessible-label: "Chrome-free 1080p local window. Connects to nothing."; clicked => { root.toggle-clean-capture(); root.focus-game(); } }
                    Button { text: root.story-open ? "Close story view" : "Crystal story view"; clicked => { root.help-open = false; root.library-open = false; root.toggle-story-view(); root.focus-game(); } }
                    Button { text: root.fanout-open ? "Close fan-out view" : "Fan-out & family tree"; clicked => { root.help-open = false; root.library-open = false; root.toggle-fanout-view(); root.focus-game(); } }
                    Button { text: "Library and saves"; accessible-label: "Library: what your saved games hold, read only"; clicked => { root.help-open = false; root.story-open = false; root.fanout-open = false; root.library-open = true; root.open-library(); } }
                    Button { text: "Export saved progress"; enabled: !root.failed && !root.closing && !root.recovering; clicked => { root.export-save(); } }
                    Button { text: root.details-open ? "Hide details" : "Show details"; clicked => { root.details-open = !root.details-open; } }
                    Button { text: "Controls help"; clicked => { root.library-open = false; root.help-open = true; } }
                }
            }
        }

        VerticalLayout {
            padding: root.clean-capture ? 0px : 16px;
            spacing: root.clean-capture ? 0px : 14px;

            if !root.clean-capture: HorizontalLayout {
                height: 44px; spacing: 12px;
                Rectangle { width: 4px; background: Theme.accent; border-radius: 2px; }
                VerticalLayout {
                    alignment: center; horizontal-stretch: 1;
                    Text { text: root.game-line; color: Theme.text; font-size: 16px; font-weight: 600; overflow: elide; }
                    Text { text: root.save-line; color: root.save-warning ? Theme.warning : Theme.text-dim; font-size: 12px; overflow: elide; }
                }
                VerticalLayout {
                    alignment: center;
                    Rectangle {
                        width: 190px; height: 32px; border-radius: 16px; border-width: 1px;
                        background: root.owner-kind == 1 ? Theme.info-dim : root.owner-kind == 0 ? Theme.accent-dim : Theme.muted;
                        border-color: root.owner-kind == 1 ? Theme.info : root.owner-kind == 0 ? Theme.accent : Theme.line-dim;
                        accessible-role: text;
                        accessible-label: "Controller: " + root.owner-text;
                        Text {
                            text: "Controller: " + root.owner-text; font-size: 13px; font-weight: 600;
                            color: root.owner-kind == 1 ? Theme.info-bright : root.owner-kind == 0 ? Theme.accent-bright : Theme.text-body;
                            horizontal-alignment: center; vertical-alignment: center;
                        }
                    }
                }
                Button {
                    text: root.owner-kind == 2 ? "Resume" : "Pause"; width: 92px;
                    accessible-label: root.owner-kind == 2 ? "Resume the game" : "Pause the game";
                    enabled: !root.failed && !root.closing;
                    clicked => { root.toggle-pause(); root.focus-game(); }
                }
                Button {
                    text: root.speed-text; width: 64px;
                    accessible-label: "Game speed. Faster speeds mute audio.";
                    enabled: !root.failed && !root.closing;
                    clicked => { root.cycle-speed(); root.focus-game(); }
                }
                Button { text: "More"; width: 76px; accessible-label: "More: theme, library, export, details, controls help"; clicked => { more-menu.show(); } }
            }

            HorizontalLayout {
                spacing: root.clean-capture ? 0px : 16px; vertical-stretch: 1;

                VerticalLayout {
                    horizontal-stretch: 1; spacing: root.clean-capture ? 0px : 8px;
                    Rectangle {
                        vertical-stretch: 1; background: Theme.screen-bg;
                        border-radius: root.clean-capture ? 0px : 10px;
                        border-width: root.clean-capture ? 0px : 1px; border-color: Theme.line;
                        game-input := FocusScope {
                            accessible-role: groupbox;
                            accessible-label: "Game screen. Arrow keys move, Z is A, X is B, Enter is Start, Space is Select, Q is L, E is R on GBA. During a hunt, only T or Stop search ends it.";
                            property <int> game-scale: max(1, min(floor((self.width - 16px) / 160px), floor((self.height - 16px) / 144px)));
                            key-pressed(event) => {
                                if event.modifiers.control || event.modifiers.alt || event.modifiers.meta { return reject; }
                                if event.text == Key.Escape && root.clean-capture { root.toggle-clean-capture(); return accept; }
                                if event.text == "t" || event.text == "T" { root.takeover-key(); return accept; }
                                let code = root.key-code(event.text);
                                if code != 0 { root.key-input(code, true); return accept; }
                                return reject;
                            }
                            key-released(event) => {
                                let code = root.key-code(event.text);
                                if code != 0 { root.key-input(code, false); return accept; }
                                return reject;
                            }
                            focus-lost => { root.release-keys(); }
                            if !root.show-active: Image {
                                width: parent.game-scale * 160px;
                                height: parent.game-scale * 144px;
                                x: (parent.width - self.width) / 2;
                                y: (parent.height - self.height) / 2;
                                source: root.game-image; image-fit: contain; image-rendering: pixelated;
                            }
                        }
                        if root.show-active && !root.help-open && !root.library-open: Rectangle {
                            background: Theme.screen-bg; border-radius: 10px;
                            border-width: root.show-phase >= 2 ? 3px : 1px;
                            border-color: root.show-phase >= 2 ? Theme.accent : Theme.line;
                            VerticalLayout {
                                padding: 12px; spacing: 10px;

                                if root.show-phase == 1: HorizontalLayout {
                                    spacing: 8px;
                                    Button {
                                        text: "Dot map"; primary: root.show-view == 0;
                                        height: 32px;
                                        clicked => { root.show-view = 0; root.set-show-view(0); root.focus-game(); }
                                    }
                                    Button {
                                        text: "Wall of games"; primary: root.show-view == 1;
                                        height: 32px;
                                        clicked => { root.show-view = 1; root.set-show-view(1); root.focus-game(); }
                                    }
                                    if root.show-view == 1: HorizontalLayout {
                                        spacing: 4px;
                                        Button {
                                            text: "12"; width: 44px; height: 32px; primary: root.show-wall-size == 0;
                                            clicked => { root.show-wall-size = 0; root.set-show-wall-size(0); root.focus-game(); }
                                        }
                                        Button {
                                            text: "24"; width: 44px; height: 32px; primary: root.show-wall-size == 1;
                                            clicked => { root.show-wall-size = 1; root.set-show-wall-size(1); root.focus-game(); }
                                        }
                                        Button {
                                            text: "48"; width: 44px; height: 32px; primary: root.show-wall-size == 2;
                                            clicked => { root.show-wall-size = 2; root.set-show-wall-size(2); root.focus-game(); }
                                        }
                                    }
                                    Rectangle { horizontal-stretch: 1; }
                                    if root.show-view == 1 && root.show-wall-label != "": Text {
                                        text: root.show-wall-label; color: Theme.text-body;
                                        font-size: 12px; vertical-alignment: center;
                                    }
                                }

                                if root.show-phase >= 2: HorizontalLayout {
                                    spacing: 8px;
                                    Rectangle {
                                        width: 84px; height: 28px; border-radius: 14px;
                                        background: Theme.accent-dim; border-width: 1px; border-color: Theme.accent;
                                        Text {
                                            text: "FOUND"; color: Theme.accent-bright;
                                            font-size: 12px; font-weight: 700; letter-spacing: 1px;
                                            horizontal-alignment: center; vertical-alignment: center;
                                        }
                                    }
                                    Rectangle {
                                        width: 84px; height: 28px; border-radius: 14px;
                                        background: Theme.info-dim; border-width: 1px; border-color: Theme.info;
                                        Text {
                                            text: root.show-replay-badge; color: Theme.info-bright;
                                            font-size: 12px; font-weight: 700; letter-spacing: 1px;
                                            horizontal-alignment: center; vertical-alignment: center;
                                        }
                                    }
                                    Text {
                                        text: root.show-replay-caption; color: Theme.text-body;
                                        font-size: 12px; vertical-alignment: center; horizontal-stretch: 1; overflow: elide;
                                    }
                                    Button {
                                        text: root.show-replay-paused ? "Resume" : "Pause"; width: 78px; height: 28px;
                                        clicked => { root.toggle-replay-pause(); }
                                    }
                                    Button {
                                        text: root.show-replay-speed; width: 52px; height: 28px;
                                        clicked => { root.cycle-replay-speed(); }
                                    }
                                }

                                if root.show-phase == 1 && root.show-view == 0: VerticalLayout {
                                    vertical-stretch: 1; spacing: 6px;
                                    Rectangle {
                                        vertical-stretch: 1; background: Theme.background; border-radius: 8px;
                                        border-width: 1px; border-color: Theme.line;
                                        dot-area := TouchArea {
                                            moved => {
                                                root.show-inspect(
                                                    self.mouse-x / max(1px, self.width),
                                                    self.mouse-y / max(1px, self.height)
                                                );
                                            }
                                            Image {
                                                width: parent.width; height: parent.height;
                                                source: root.show-dot-image; image-fit: contain;
                                            }
                                        }
                                    }
                                    HorizontalLayout {
                                        spacing: 12px;
                                        Text { text: "Y: Attack DV (0-15)   X: DEF+SPD+SPC (0-45; green band = 10/10/10)"; color: Theme.text-dim; font-size: 11px; horizontal-stretch: 1; }
                                        Text { text: "Blue: try   Gold: best   Green: hit"; color: Theme.text-dim; font-size: 11px; }
                                    }
                                }

                                if root.show-phase == 1 && root.show-view == 1: Rectangle {
                                    vertical-stretch: 1; background: Theme.screen-bg;
                                    Image {
                                        width: parent.width; height: parent.height;
                                        source: root.show-wall-image; image-fit: contain; image-rendering: pixelated;
                                    }
                                }

                                if root.show-phase >= 2: Rectangle {
                                    vertical-stretch: 1; background: Theme.background; border-radius: 8px;
                                    border-width: 2px; border-color: Theme.accent-dim;
                                    property <int> replay-scale: max(1, min(floor((self.width - 16px) / 160px), floor((self.height - 16px) / 144px)));
                                    Image {
                                        width: parent.replay-scale * 160px;
                                        height: parent.replay-scale * 144px;
                                        x: (parent.width - self.width) / 2;
                                        y: (parent.height - self.height) / 2;
                                        source: root.game-image; image-fit: contain; image-rendering: pixelated;
                                    }
                                }

                                if root.show-phase == 1 && root.show-view == 0: Text {
                                    text: root.show-hover-text; color: Theme.text-body;
                                    font-size: 12px; horizontal-alignment: center; overflow: elide;
                                }
                                if root.show-phase == 1 && root.show-view == 1: Text {
                                    text: "Sampled games (" + root.show-wall-label + "). Each tile replays a real attempt from the search checkpoint.";
                                    color: Theme.text-dim; font-size: 12px; horizontal-alignment: center; overflow: elide;
                                }
                                if root.show-phase >= 2: VerticalLayout {
                                    spacing: 2px;
                                    Text {
                                        text: root.show-celebration-title; color: Theme.accent-bright;
                                        font-size: 16px; font-weight: 600; horizontal-alignment: center;
                                    }
                                    Text {
                                        text: root.show-celebration-subtitle; color: Theme.text-body;
                                        font-size: 12px; horizontal-alignment: center; overflow: elide;
                                    }
                                }
                            }
                        }
                        if root.story-open && !root.clean-capture && !root.help-open && !root.library-open: Rectangle {
                            background: Theme.background; border-radius: 10px;
                            accessible-role: groupbox;
                            accessible-label: "Crystal story view showing goal, team, legal options, chooser, pacing, and timeline markers.";
                            VerticalLayout {
                                padding: 10px; spacing: 8px;
                                HorizontalLayout {
                                    spacing: 8px;
                                    Text { text: root.story-summary-text; color: Theme.text-body; font-size: 12px; horizontal-stretch: 1; vertical-alignment: center; overflow: elide; }
                                    Button { text: "Close"; width: 80px; height: 28px; clicked => { root.toggle-story-view(); root.focus-game(); } }
                                }
                                Image {
                                    vertical-stretch: 1;
                                    source: root.story-image; image-fit: contain;
                                }
                            }
                        }
                        if root.fanout-open && !root.clean-capture && !root.help-open && !root.library-open: Rectangle {
                            background: Theme.background; border-radius: 10px;
                            accessible-role: groupbox;
                            accessible-label: "Fan-out race and family tree view with 1.4-second delayed recorded effects.";
                            VerticalLayout {
                                padding: 10px; spacing: 8px;
                                HorizontalLayout {
                                    spacing: 6px;
                                    Text { text: "Pick winner:"; color: Theme.text-dim; font-size: 12px; vertical-alignment: center; }
                                    ComboBox { model: root.fanout-branches; current-index <=> root.fanout-pick-index; width: 150px; }
                                    Button { text: "Pick"; width: 60px; height: 28px; clicked => { root.pick-fanout-winner(root.fanout-pick-index); root.focus-game(); } }
                                    Button { text: root.reduced-motion ? "Calm: On" : "Calm: Off"; width: 84px; height: 28px; clicked => { root.toggle-reduced-motion(); root.focus-game(); } }
                                    Button { text: root.fanout-muted ? "Mute: On" : "Mute: Off"; width: 84px; height: 28px; clicked => { root.toggle-fanout-mute(); root.focus-game(); } }
                                    Button { text: "Open set-aside"; width: 112px; height: 28px; clicked => { root.open-set-aside-branch(); root.focus-game(); } }
                                    Rectangle { horizontal-stretch: 1; }
                                    Button { text: "Close"; width: 68px; height: 28px; clicked => { root.toggle-fanout-view(); root.focus-game(); } }
                                }
                                Text { text: root.fanout-summary-text; color: Theme.text-body; font-size: 11px; overflow: elide; }
                                Image {
                                    vertical-stretch: 1;
                                    source: root.fanout-image; image-fit: contain;
                                }
                            }
                        }
                        if root.help-open: Rectangle {
                            background: Theme.background; border-radius: 10px;
                            VerticalLayout {
                                alignment: center; padding: 48px; spacing: 12px;
                                Text { text: "Controls"; color: Theme.text; font-size: 22px; font-weight: 600; }
                                Body { text: "Keyboard: arrow keys move, Z is A, X is B, Enter is Start, Space is Select, Q is L and E is R on GBA. Click the game first so it has keyboard focus."; }
                                Body { text: "Gamepad: d-pad or left stick moves; east is A, south is B, shoulder triggers are L and R on GBA."; }
                                Body { text: "While the co-player plays or searches, any key or button takes the controller back at once."; }
                                HorizontalLayout { alignment: start; Button { text: "Got it"; width: 120px; clicked => { root.help-open = false; root.focus-game(); } } }
                            }
                        }
                        if root.library-open: Rectangle {
                            background: Theme.background; border-radius: 10px;
                            accessible-role: groupbox;
                            accessible-label: "Library. Read only.";
                            VerticalLayout {
                                padding: 24px; spacing: 12px;
                                HorizontalLayout {
                                    spacing: 12px;
                                    VerticalLayout {
                                        horizontal-stretch: 1; spacing: 2px;
                                        Text { text: "Library"; color: Theme.text; font-size: 22px; font-weight: 600; }
                                        Body { text: "Read only. Nothing here changes a save, a Pokémon, or a cartridge."; color: Theme.text-dim; font-size: 12px; }
                                    }
                                    VerticalLayout {
                                        alignment: start;
                                        Button { text: "Close"; width: 92px; accessible-label: "Close the library"; clicked => { root.library-open = false; root.focus-game(); } }
                                    }
                                }
                                Flickable {
                                    vertical-stretch: 1;
                                    content-height: library-content.preferred-height;
                                    library-content := VerticalLayout {
                                        width: parent.width; spacing: 8px; alignment: start;
                                        Caption { text: "THIS GAME"; }
                                        for line in root.library-dex: Body { text: line; }
                                        Rectangle { height: 6px; }
                                        Caption { text: "SAVED GAMES"; }
                                        for save in root.library-saves: VerticalLayout {
                                            spacing: 2px;
                                            Text { text: save.title; color: Theme.text; font-size: 14px; font-weight: 600; overflow: elide; }
                                            Body { text: save.detail; font-size: 12px; }
                                        }
                                        Rectangle { height: 6px; }
                                        Caption { text: "TAKING A SAVE TO A CARTRIDGE"; }
                                        for line in root.library-cartridge: Body { text: line; font-size: 12px; }
                                    }
                                }
                            }
                        }
                    }
                    if root.show-hint && !root.help-open && !root.library-open && !root.show-active && !root.clean-capture: Text {
                        text: "Arrow keys move. Z is A, X is B, Enter is Start, Space is Select. Click the game to play.";
                        color: Theme.text-muted; font-size: 12px; horizontal-alignment: center;
                    }
                }

                if !root.clean-capture: VerticalLayout {
                    width: 340px; spacing: 12px;

                    Card {
                        VerticalLayout {
                            padding: 12px; spacing: 7px;
                            Caption { text: "TEAM"; }
                            if root.team.length == 0: Body { text: root.team-note; color: Theme.text-dim; font-size: 12px; }
                            for member in root.team: HorizontalLayout {
                                spacing: 8px; height: 20px;
                                Text { text: member.name; color: Theme.text; font-weight: 600; horizontal-stretch: 1; overflow: elide; vertical-alignment: center; }
                                if member.note != "": Text { text: member.note; color: Theme.accent; font-size: 12px; vertical-alignment: center; }
                                Text { text: "Lv " + member.level; color: Theme.text-body; font-size: 12px; width: 40px; vertical-alignment: center; }
                                VerticalLayout {
                                    alignment: center; width: 76px;
                                    Meter {
                                        fraction: member.hp / max(1, member.max-hp);
                                        fill: member.hp * 5 <= member.max-hp ? Theme.error : member.hp * 2 <= member.max-hp ? Theme.warning : Theme.success;
                                    }
                                }
                            }
                        }
                    }

                    Card {
                        vertical-stretch: 1;
                        VerticalLayout {
                            padding: 14px; spacing: 9px;

                            if root.panel == "play" || root.panel == "task": VerticalLayout {
                                alignment: start;
                                spacing: 8px;
                                Caption { text: "NOW"; }
                                Text { text: root.activity-title; color: Theme.text; font-size: 20px; font-weight: 600; wrap: word-wrap; }
                                Body { text: root.activity-text; }
                                if root.progress-visible: VerticalLayout {
                                    spacing: 4px;
                                    Meter { fraction: root.progress; }
                                    Text { text: root.progress-text; color: Theme.text-dim; font-size: 12px; }
                                }
                                for fact in root.facts: Body { text: fact; font-size: 12px; color: Theme.text-body; }
                                if root.stats.length > 0: VerticalLayout {
                                    spacing: 5px;
                                    Caption { text: root.stats-title; }
                                    for stat in root.stats: StatRow { label: stat.label; value: stat.value; maximum: stat.maximum; }
                                }
                                if root.show-active && root.show-near-misses.length > 0: VerticalLayout {
                                    spacing: 3px;
                                    Caption { text: "NEAR MISSES"; }
                                    for miss in root.show-near-misses: Text {
                                        text: miss; color: Theme.info-bright; font-size: 11px; overflow: elide;
                                    }
                                }
                            }

                            if root.panel == "tasks": VerticalLayout {
                                alignment: start;
                                spacing: 8px;
                                Caption { text: "HAND OVER"; }
                                Body { text: "Choose what the co-player does next. Any key takes the controller back."; }
                                for task[index] in root.tasks: VerticalLayout {
                                    spacing: 3px;
                                    Button { text: task.title; enabled: task.available; clicked => { root.choose-task(index); root.focus-game(); } }
                                    Body { text: task.detail; font-size: 12px; color: Theme.text-dim; }
                                }
                            }

                            if root.panel == "search-setup": VerticalLayout {
                                alignment: start;
                                spacing: 6px;
                                Caption { text: "FIND A STARTER"; }
                                Text { text: "Find a starter"; color: Theme.text; font-size: 20px; font-weight: 600; }
                                Caption { text: "GOAL"; }
                                ComboBox { model: root.shiny-supported ? ["The perfect shiny (15/10/10/10)", "Any shiny", "Best stats in the budget"] : ["Perfect stats (15/15/15/15)", "Best stats in the budget"]; current-index <=> root.hunt-target; }
                                if root.choose-starter: Caption { text: "STARTER"; }
                                if root.choose-starter: ComboBox { model: root.kanto-starters ? ["Charmander", "Squirtle", "Bulbasaur"] : ["Cyndaquil", "Totodile", "Chikorita"]; current-index <=> root.hunt-starter; }
                                Caption { text: "ATTEMPTS"; }
                                ComboBox { model: ["500", "5,000", "50,000", "Until found"]; current-index <=> root.hunt-budget; }
                                Caption { text: "BACKGROUND COPIES"; }
                                HorizontalLayout {
                                    spacing: 8px;
                                    Text { text: "Up to"; color: Theme.text-body; vertical-alignment: center; }
                                    SpinBox { minimum: 1; maximum: 16; value <=> root.hunt-workers; }
                                    Text { text: "at once"; color: Theme.text-body; vertical-alignment: center; }
                                }
                                Caption { text: "STARTER NICKNAME"; }
                                LineEdit {
                                    text <=> root.hunt-nickname;
                                    placeholder-text: "Optional (blank uses default name)";
                                    accessible-label: "Starter nickname, optional. Leave blank to keep the default game name.";
                                }
                                Body {
                                    font-size: 12px; color: Theme.text-dim;
                                    text: root.nickname-note;
                                }
                                Body {
                                    font-size: 12px; color: Theme.text-dim;
                                    text: "The co-player walks to the starter, then background copies try different timings. Press Stop search or T to end the hunt. Your save changes only if you keep a result.";
                                }
                            }

                            if root.panel == "result": VerticalLayout {
                                alignment: start;
                                spacing: 8px;
                                Caption { text: "KEEP CARD"; }
                                Text { text: root.activity-title; color: Theme.text; font-size: 20px; font-weight: 600; wrap: word-wrap; }
                                Body { text: root.activity-text; }
                                if root.stats.length > 0: VerticalLayout {
                                    spacing: 5px;
                                    Caption { text: root.stats-title; }
                                    for stat in root.stats: StatRow { label: stat.label; value: stat.value; maximum: stat.maximum; }
                                }
                                Caption { text: "STARTER NICKNAME"; }
                                LineEdit {
                                    text <=> root.hunt-nickname;
                                    placeholder-text: "Blank uses default name";
                                    accessible-label: "Editable starter nickname before keeping.";
                                }
                                for fact in root.facts: Body { text: fact; font-size: 12px; color: Theme.text-body; }
                            }

                            Rectangle { vertical-stretch: 1; }

                            if root.panel == "play" && root.recovering: Button { text: "Resume recovered save"; height: 38px; primary: true; clicked => { root.toggle-pause(); root.focus-game(); } }
                            if root.panel == "play" && root.close-failed: Button { text: "Close using last saved revision"; height: 38px; primary: true; clicked => { root.force-close(); } }
                            if root.panel == "play" && root.tasks-supported: Button {
                                text: "Hand over";
                                primary: true;
                                accessible-label: "Hand over: choose a task for the co-player";
                                height: 40px; enabled: !root.failed && !root.closing && !root.recovering;
                                clicked => { root.panel = "tasks"; }
                            }
                            if root.panel == "task": Button { text: root.primary-text; primary: true; height: 40px; clicked => { root.take-control(); root.focus-game(); } }
                            if root.panel == "tasks": Button { text: "Back"; height: 36px; clicked => { root.panel = "play"; } }
                            if root.panel == "search-setup": HorizontalLayout {
                                spacing: 8px;
                                Button { text: "Back"; height: 38px; clicked => { root.panel = "tasks"; } }
                                Button { text: "Start search"; primary: true; accessible-label: "Start the starter search"; height: 38px; horizontal-stretch: 1; clicked => { root.start-hunt(); root.focus-game(); } }
                            }
                            if root.panel == "result": VerticalLayout {
                                spacing: 8px;
                                Button { text: "Keep it in my game"; primary: true; accessible-label: "Keep this starter: replay it and save in your game"; height: 40px; clicked => { root.keep-result(); root.focus-game(); } }
                                HorizontalLayout {
                                    spacing: 8px;
                                    Button { text: "Search more"; height: 36px; horizontal-stretch: 1; clicked => { root.search-more(); root.focus-game(); } }
                                    Button { text: "Not now"; accessible-label: "Not now: leave this result recorded and return to the game"; height: 36px; horizontal-stretch: 1; clicked => { root.later-result(); root.focus-game(); } }
                                }
                            }
                        }
                    }

                    if root.events.length > 0 && (root.panel == "play" || root.panel == "task"): Card {
                        VerticalLayout {
                            padding: 12px; spacing: 4px;
                            Caption { text: "RECENT"; }
                            for event in root.events: Text { text: event; color: Theme.text-body; font-size: 12px; overflow: elide; }
                        }
                    }

                    if root.details-open: Card {
                        VerticalLayout {
                            padding: 12px; spacing: 4px;
                            Caption { text: "DETAILS"; }
                            Text { text: root.details-text; color: Theme.text-dim; font-size: 12px; wrap: word-wrap; }
                        }
                    }
                }
            }
        }
    }

    // The Library start screen: the player's games on the left, adding one
    // on the right. The same two columns as the session window.
    export component StartWindow inherits Window {
        title: "PokéBrute";
        preferred-width: 1120px; preferred-height: 700px;
        min-width: 760px; min-height: 480px;
        background: Theme.background;
        default-font-size: 14px;

        in property <string> theme-name: "Night";
        in property <bool> theme-dark: true;
        in property <string> folder-line;
        // A result or a problem that belongs to no single card.
        in property <string> notice;
        in property <bool> notice-warning: false;
        // What is running now. Nothing else starts until it ends.
        in property <string> busy;
        in property <bool> loading: true;
        in property <[GameCard]> games;
        in property <int> copies: 0;
        in property <bool> copies-shown: false;

        in-out property <string> rom-path;
        in-out property <string> save-path;
        in property <string> add-problem;
        in property <string> found-title;
        in property <string> found-save;
        in property <[Ability]> found-abilities;
        in property <bool> reader-found: false;
        in property <string> reader-line;
        in-out property <bool> tools-open: false;
        in-out property <int> lets-play-goal: 0;
        in-out property <int> lets-play-value: 0;
        in property <string> tools-notice;

        callback cycle-theme();
        callback refresh();
        callback open-game(int);
        callback review-game(int);
        callback accept-game(int);
        callback leave-review();
        callback toggle-copies();
        callback paths-edited();
        callback check-files();
        callback add-game(bool);
        callback read-cartridge();
        callback toggle-tools();
        callback set-lets-play-goal(int);
        callback set-lets-play-value(int);
        callback open-tool(string);
        callback focus-tools();

        focus-tools => { tools-btn.focus(); }

        init => { Palette.color-scheme = root.theme-dark ? ColorScheme.dark : ColorScheme.light; }
        changed theme-dark => { Palette.color-scheme = root.theme-dark ? ColorScheme.dark : ColorScheme.light; }

        property <bool> idle: root.busy == "";

        start-keys := FocusScope {
            key-pressed(event) => {
                if event.text == Key.Escape && root.tools-open {
                    root.toggle-tools();
                    root.focus-tools();
                    return accept;
                }
                return reject;
            }
            VerticalLayout {
            padding: 16px; spacing: 14px;

            HorizontalLayout {
                height: 44px; spacing: 12px;
                Rectangle { width: 4px; background: Theme.accent; border-radius: 2px; }
                VerticalLayout {
                    alignment: center; horizontal-stretch: 1;
                    Text { text: "Your games"; color: Theme.text; font-size: 16px; font-weight: 600; overflow: elide; }
                    Text { text: root.folder-line; color: Theme.text-dim; font-size: 12px; overflow: elide; }
                }
                tools-btn := Button {
                    text: root.tools-open ? "Hide tools" : "Tools"; width: 100px;
                    accessible-label: "Tools menu: starter search, wild hunt, library, cartridge reader, export save. Press Escape while open to close.";
                    clicked => { root.toggle-tools(); }
                }
                Button { text: "Look again"; width: 104px; enabled: root.idle; accessible-label: "Look again for games and for a cartridge reader"; clicked => { root.refresh(); } }
                Button { text: "Theme: " + root.theme-name; width: 168px; clicked => { root.cycle-theme(); } }
            }

            if root.tools-open: Card {
                border-color: Theme.line-dim;
                accessible-role: groupbox;
                accessible-label: "Tools menu. Keyboard reachable with Tab and Enter.";
                VerticalLayout {
                    padding: 12px; spacing: 8px;
                    Caption { text: "TOOLS"; }
                    HorizontalLayout {
                        spacing: 8px;
                        Button {
                            text: "Starter search"; height: 34px;
                            accessible-label: "Starter search tool: opens a game to search starter DVs or shinies";
                            clicked => { root.open-tool("starter-search"); }
                        }
                        Button {
                            text: "Wild hunt (CLI)"; height: 34px;
                            accessible-label: "Wild hunt tool: command-line wild, fishing, headbutt, and Odd Egg hunts";
                            clicked => { root.open-tool("wild-hunt"); }
                        }
                        Button {
                            text: "Library"; height: 34px;
                            accessible-label: "Library tool: inspect saved games and collections read only";
                            clicked => { root.open-tool("library"); }
                        }
                        Button {
                            text: "Cartridge"; height: 34px;
                            accessible-label: "Cartridge reader tool: read-only GB Operator backup";
                            clicked => { root.open-tool("cartridge"); }
                        }
                        Button {
                            text: "Export save"; height: 34px;
                            accessible-label: "Export save tool: write a 32,768-byte save with receipt from an open game";
                            clicked => { root.open-tool("export"); }
                        }
                    }
                    if root.tools-notice != "": Body { text: root.tools-notice; color: Theme.text-dim; font-size: 12px; }
                }
            }

            if root.busy != "" || root.notice != "": Rectangle {
                background: Theme.surface; border-radius: 8px; border-width: 1px;
                border-color: root.busy == "" && root.notice-warning ? Theme.warning : Theme.line-dim;
                accessible-role: text;
                accessible-label: root.busy != "" ? root.busy : root.notice;
                VerticalLayout {
                    padding: 10px; padding-left: 14px; padding-right: 14px;
                    Body { text: root.busy != "" ? root.busy : root.notice; color: root.busy == "" && root.notice-warning ? Theme.warning : Theme.text; }
                }
            }

            HorizontalLayout {
                spacing: 16px; vertical-stretch: 1;

                games-view := Flickable {
                    horizontal-stretch: 1; min-width: 320px;
                    content-width: self.width;
                    content-height: max(self.height, games-column.preferred-height);
                    // Tab can reach a button that is scrolled out of view.
                    function reveal(top: length, bottom: length) {
                        if top + self.content-y < 0px { self.content-y = min(0px, 8px - top); }
                        else if bottom + self.content-y > self.height { self.content-y = self.height - bottom; }
                    }
                    games-column := VerticalLayout {
                        width: games-view.width; spacing: 10px; alignment: start;

                        Card {
                            border-color: Theme.accent-dim;
                            accessible-role: groupbox;
                            accessible-label: "Let's Play start card. Choose a goal and what to value. Crystal first; other games note what is missing.";
                            VerticalLayout {
                                padding: 14px; spacing: 8px;
                                HorizontalLayout {
                                    spacing: 10px;
                                    Rectangle { width: 4px; background: Theme.accent; border-radius: 2px; }
                                    VerticalLayout {
                                        horizontal-stretch: 1; spacing: 2px;
                                        Text { text: "Let's Play"; color: Theme.text; font-size: 18px; font-weight: 600; }
                                        Body { text: "Choose a game below to watch and play along. Tools stay in the Tools menu."; color: Theme.text-dim; font-size: 12px; }
                                    }
                                }
                                HorizontalLayout {
                                    spacing: 12px;
                                    VerticalLayout {
                                        spacing: 4px; horizontal-stretch: 1;
                                        Caption { text: "GOAL"; }
                                        ComboBox {
                                            model: ["Next badge", "Episode 1 / Headbutt"];
                                            current-index <=> root.lets-play-goal;
                                            accessible-label: "Goal: next badge or Episode 1 through Headbutt";
                                            selected => { root.set-lets-play-goal(root.lets-play-goal); }
                                        }
                                    }
                                    VerticalLayout {
                                        spacing: 4px; horizontal-stretch: 1;
                                        Caption { text: "VALUE"; }
                                        ComboBox {
                                            model: ["Safe (fewest losses)", "Rare finds (shinies)", "Fastest time"];
                                            current-index <=> root.lets-play-value;
                                            accessible-label: "What to value: safe, rare finds, or fastest time";
                                            selected => { root.set-lets-play-value(root.lets-play-value); }
                                        }
                                    }
                                }
                                Body { text: "Crystal 1.1: Watch Crystal Episode 1 via Hand over inside any Crystal session (T or Stop episode to take over), plus story view, starter search, shiny hunt, and export."; font-size: 12px; color: Theme.accent-bright; }
                                Body { text: "Red, Blue, Yellow: starter search, shiny hunt, Route 1 co-play, and export (no full story yet). LeafGreen 1.0, Emerald: play, L/R keys, and live reads (no full story co-play yet)."; font-size: 11px; color: Theme.text-dim; }
                            }
                        }

                        if root.games.length == 0 && root.loading: Body { text: "Reading your games."; color: Theme.text-dim; }
                        if root.games.length == 0 && !root.loading: Card {
                            VerticalLayout {
                                padding: 24px; spacing: 10px;
                                Text { text: "No games yet"; color: Theme.text; font-size: 22px; font-weight: 600; }
                                Body { text: "Add a game file you have, with its save if you want to carry on from it. With a GB Operator plugged in, a cartridge can be read here too."; }
                                Body { text: "Your files are copied. The originals, and the cartridge, are never changed."; }
                                Body { text: "Works with the English versions of Red, Blue, Yellow, and Crystal. LeafGreen 1.0 and Emerald open here for playing only."; color: Theme.text-dim; }
                            }
                        }

                        for game[index] in root.games: card := Card {
                            border-color: game.kind == 2 ? Theme.warning : Theme.line;
                            accessible-role: groupbox;
                            accessible-label: game.title + ". " + game.player + ". " + game.team + " " + game.when + " " + game.note;
                            VerticalLayout {
                                padding: 14px; spacing: 8px;
                                HorizontalLayout {
                                    spacing: 14px;
                                    VerticalLayout {
                                        horizontal-stretch: 1; spacing: 4px; alignment: center;
                                        HorizontalLayout {
                                            spacing: 10px;
                                            Text { text: game.title; color: Theme.text; font-size: 17px; font-weight: 600; vertical-alignment: center; }
                                            Text { text: game.player; color: Theme.text-body; font-size: 13px; horizontal-stretch: 1; overflow: elide; vertical-alignment: center; }
                                        }
                                        if game.team != "": Body { text: game.team; }
                                        if game.when != "": Body { text: game.when; color: Theme.text-dim; font-size: 12px; }
                                    }
                                    VerticalLayout {
                                        alignment: center;
                                        if game.kind == 0: Button {
                                            text: "Play"; width: 92px; height: 36px; primary: game.primary; enabled: root.idle;
                                            accessible-label: "Play " + game.title + " " + game.player;
                                            clicked => { root.open-game(index); }
                                            changed has-focus => { if self.has-focus { games-view.reveal(card.y, card.y + card.height); } }
                                        }
                                        if game.kind == 2 && !game.reviewing: Button {
                                            text: "Review"; width: 92px; height: 36px; enabled: root.idle;
                                            accessible-label: "Review the interrupted save of " + game.title + " " + game.player;
                                            clicked => { root.review-game(index); }
                                            changed has-focus => { if self.has-focus { games-view.reveal(card.y, card.y + card.height); } }
                                        }
                                    }
                                }
                                if game.note != "": Body { text: game.note; font-size: 12px; color: game.kind == 0 ? Theme.text-dim : Theme.warning; }
                                if game.reviewing: HorizontalLayout {
                                    spacing: 8px; alignment: start;
                                    Button {
                                        text: "Accept this save"; height: 36px; primary: true; enabled: root.idle;
                                        accessible-label: "Accept this save and stop asking about the entries listed";
                                        clicked => { root.accept-game(index); }
                                        changed has-focus => { if self.has-focus { games-view.reveal(card.y, card.y + card.height); } }
                                    }
                                    Button {
                                        text: "Not now"; height: 36px; enabled: root.idle;
                                        accessible-label: "Not now: change nothing";
                                        clicked => { root.leave-review(); }
                                        // Where Review was pressed. The safe answer, so that
                                        // pressing Enter twice accepts nothing.
                                        init => { self.focus(); }
                                    }
                                }
                            }
                        }

                        if root.copies > 0: HorizontalLayout {
                            alignment: start;
                            Button {
                                text: root.copies-shown ? "Hide search copies" : root.copies == 1 ? "Show 1 search copy" : "Show " + root.copies + " search copies";
                                accessible-label: self.text + ": copies of your games that a starter search left with a find";
                                clicked => { root.toggle-copies(); }
                            }
                        }
                    }
                }

                side-view := Flickable {
                    width: 340px;
                    content-width: self.width;
                    content-height: max(self.height, side.preferred-height);
                    // The cartridge card can be below a small window.
                    function to-end() { self.content-y = min(0px, self.height - self.content-height); }
                    side := VerticalLayout {
                        width: side-view.width; spacing: 12px; alignment: start;
                        Card {
                            VerticalLayout {
                                padding: 14px; spacing: 8px;
                                Caption { text: "ADD A GAME"; }
                                Text { text: "Game file"; color: Theme.text-body; font-size: 13px; }
                                LineEdit {
                                    text <=> root.rom-path; placeholder-text: "Path to a .gb, .gbc or .gba file"; enabled: root.idle;
                                    accessible-label: "Game file: path to a .gb, .gbc or .gba file";
                                    edited => { root.paths-edited(); }
                                    accepted => { root.check-files(); }
                                    changed has-focus => { if self.has-focus { side-view.content-y = 0px; } }
                                }
                                Text { text: "Save file, if you have one"; color: Theme.text-body; font-size: 13px; }
                                LineEdit {
                                    text <=> root.save-path; placeholder-text: "Empty starts a new game"; enabled: root.idle;
                                    accessible-label: "Save file, optional. Empty starts a new game.";
                                    edited => { root.paths-edited(); }
                                    accepted => { root.check-files(); }
                                }
                                if root.add-problem != "": Body { text: root.add-problem; color: Theme.warning; }
                                if root.found-title == "": Button {
                                    text: "Check the files"; height: 36px; enabled: root.idle && root.rom-path != "";
                                    accessible-label: "Check the files: identify the game before anything is added";
                                    clicked => { root.check-files(); }
                                }
                                if root.found-title != "": VerticalLayout {
                                    spacing: 8px;
                                    Rectangle { height: 1px; background: Theme.line; }
                                    Text { text: root.found-title; color: Theme.text; font-size: 20px; font-weight: 600; wrap: word-wrap; }
                                    Body { text: root.found-save; }
                                    HorizontalLayout {
                                        spacing: 8px;
                                        Button { text: "Add and play"; height: 38px; primary: true; horizontal-stretch: 1; enabled: root.idle; clicked => { root.add-game(true); } }
                                        Button { text: "Just add"; height: 38px; enabled: root.idle; accessible-label: "Just add: keep it in the library and stay here"; clicked => { root.add-game(false); } }
                                    }
                                    for ability in root.found-abilities: VerticalLayout {
                                        spacing: 1px;
                                        Text { text: ability.name + (ability.available ? "" : ": not here"); color: ability.available ? Theme.text : Theme.text-dim; font-size: 12px; font-weight: 600; }
                                        Body { text: ability.note; color: Theme.text-dim; font-size: 12px; }
                                    }
                                }
                            }
                        }
                        Card {
                            VerticalLayout {
                                padding: 14px; spacing: 8px;
                                Caption { text: "FROM A CARTRIDGE"; }
                                Body { text: root.reader-line; font-size: 12px; color: Theme.text-dim; }
                                if root.reader-found: Button {
                                    text: "Read the cartridge"; height: 36px; enabled: root.idle;
                                    accessible-label: "Read the cartridge: copy its game and save. Nothing is written to it.";
                                    clicked => { root.read-cartridge(); }
                                    changed has-focus => { if self.has-focus { side-view.to-end(); } }
                                }
                            }
                        }
                    }
                }
            }
        }
        }
    }
}
