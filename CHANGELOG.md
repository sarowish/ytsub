# Changelog
All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]
### Added
- Add `wrap_list_navigation` to control whether navigation wraps between the first and last list items.
- Add `clear_progress` command, bound to `M` by default, to clear the selected video's saved playback progress.
- Add `local_concurrency` (default 48) and `invidious_concurrency` (default 12) to configure how many channels are refreshed or imported at once, instead of using the number of CPU threads.

### Changed
- Reduce UI stalls while refreshing by using SQLite's write-ahead logging for the database.
- Speed up refreshing with the Local API by requesting smaller responses.
- Avoid slow refreshes with the Local API when YouTube takes long to respond to a request, by sending it a second time.

### Fixed
- Fix "Sign in to confirm you're not a bot" errors with the Local API, caused by YouTube's larger homepage response headers breaking the visitor ID fetch.
- Keep a video selected when the selected one gets hidden during a refresh.
- Mark channels as failed instead of refreshed when their videos can't be saved.
- Fix imports reporting channels as subscribed when they couldn't be saved to the database.
- Fix a crash when confirming an import again while it is still running.
- Don't refresh channels again while they are already being refreshed.

## [0.11.1] - 2026-10-22
### Fixed
- Pin `h2` to 0.4.18 to prevent failures during large Local API refreshes.
[`2a318a4`](https://github.com/sarowish/ytsub/commit/2a318a4)
- Show a dedicated error for YouTube's temporary "Sign in to confirm you're not a bot" response.
[`59b3cf8`](https://github.com/sarowish/ytsub/commit/59b3cf8)
- Show the underlying yt-dlp error when mpv uses yt-dlp.
[`f70c89c`](https://github.com/sarowish/ytsub/commit/f70c89c)
- Wait until all channel updates are applied before reporting refresh duration.
[`5446e49`](https://github.com/sarowish/ytsub/commit/5446e49)
- Fix captions when YouTube omits the `fmt` parameter by setting `fmt=vtt` explicitly instead of relying on string replacement.
[`d3c2209`](https://github.com/sarowish/ytsub/commit/d3c2209)
- Keep collecting captions after an error instead of stopping at the first failure.
[`b431e99`](https://github.com/sarowish/ytsub/commit/b431e99)
- Keep active searches and cancellation recovery consistent when lists change during refreshes.
[`751b582`](https://github.com/sarowish/ytsub/commit/751b582)
- Enforce subtitle selection rules when initializing stream formats, preventing multiple subtitles from being selected for VLC.
[`f0b301a`](https://github.com/sarowish/ytsub/commit/f0b301a)
- Replace stale thumbnails with a blank area if the selected thumbnail hasn't loaded after a short delay.
[`53b9181`](https://github.com/sarowish/ytsub/commit/53b9181)

## [0.11.0] - 2026-08-28
### Added
- Add mpv audio and video playback controls to the TUI.
[`3602a9e`](https://github.com/sarowish/ytsub/commit/3602a9e)
[`3c661ef`](https://github.com/sarowish/ytsub/commit/3c661ef)
- Make channel refresh symbols and Unicode progress bar configurable.
[`6666b25`](https://github.com/sarowish/ytsub/commit/6666b25)
- Add separate proxy configuration for requests and mpv/yt-dlp playback.
[`7f6c40e`](https://github.com/sarowish/ytsub/commit/7f6c40e)
- Save playback progress and resume from the last position.
[`01e7b4b`](https://github.com/sarowish/ytsub/commit/01e7b4b)
- Add commands for copying the playing video link with a timestamp.
[`52dac82`](https://github.com/sarowish/ytsub/commit/52dac82)
- Automatically back up existing databases before applying schema migrations.
[`3bbe749`](https://github.com/sarowish/ytsub/commit/3bbe749)
- Add a command to downgrade the database schema for compatibility with older ytsub versions.
[`38c3d23`](https://github.com/sarowish/ytsub/commit/38c3d23)
- Show playback percentage indicators beside video titles.
[`646b0ca`](https://github.com/sarowish/ytsub/commit/646b0ca)
- Add an option to disable automatic watched marking.
[`68d5989`](https://github.com/sarowish/ytsub/commit/68d5989)

### Changed
- Mark videos as watched when playback reaches EOF or ends past a configurable threshold.
[`1de619d`](https://github.com/sarowish/ytsub/commit/1de619d)

### Fixed
- Don't show delayed thumbnails from previously selected videos.
[`181a5c0`](https://github.com/sarowish/ytsub/commit/181a5c0)
- Allow the `-` key to be used in key bindings.
[`c9caab1`](https://github.com/sarowish/ytsub/commit/c9caab1)
- Use the visionOS player client when fetching Local API stream formats.
[`148d048`](https://github.com/sarowish/ytsub/commit/148d048)
- Keep the cursor visible when input text exceeds the available width.
[`e5724c7`](https://github.com/sarowish/ytsub/commit/e5724c7)
- Keep new and members-only indicators visible when video titles exceed their table column.
[`757d887`](https://github.com/sarowish/ytsub/commit/757d887)
- Preserve themed indicator colors in highlighted channel and video rows.
[`014f7e4`](https://github.com/sarowish/ytsub/commit/014f7e4)

## [0.10.0] - 2026-05-27
### Added
- Show progress and completion messages when loading more videos.
[`18bc47`](https://github.com/sarowish/ytsub/commit/18bc47)

### Changed
- Include channel name while searching in latest videos mode.
[`787a43`](https://github.com/sarowish/ytsub/commit/787a43)

### Fixed
- Detect members only status shorts and streams when using Local API.
[`f5fd56`](https://github.com/sarowish/ytsub/commit/f5fd56)
- Don't overwrite the "There are no channels to retry refreshing" warning with a refresh failure message.
[`0819e3`](https://github.com/sarowish/ytsub/commit/0819e3)
- Handle view counts with omitted "views" text in Local API responses.
[`f22350`](https://github.com/sarowish/ytsub/commit/f22350)
- Handle new video response for upcoming videos in the Local API.
[`d0f855`](https://github.com/sarowish/ytsub/commit/d0f855)
- Handle new streams tab response in the Local API.
[`0c68cf`](https://github.com/sarowish/ytsub/commit/0c68cf)
- Try to avoid SABR-only player responses when using Local API.
[`cdd9ee`](https://github.com/sarowish/ytsub/commit/cdd9ee)
- Handle the case where YouTube returns stream formats without URLs.
[`f35c77`](https://github.com/sarowish/ytsub/commit/f35c77)
- Retain the Invidious error reason when stream formats are unavailable.
[`70babc`](https://github.com/sarowish/ytsub/commit/70babc)

## [0.9.0] - 2026-04-28
### Added
- Add Überzug++ as fallback for image rendering.
[`c246d1`](https://github.com/sarowish/ytsub/commit/c246d1)
- Add Unicode half-blocks image rendering as fallback.
[`ab7bda`](https://github.com/sarowish/ytsub/commit/ab7bda)
- Add a command for copying links to clipboard.
[`00ff08`](https://github.com/sarowish/ytsub/commit/00ff08)
- Add chafa as fallback for image rendering.
[`794934`](https://github.com/sarowish/ytsub/commit/794934)
- Add full-page and half-page navigation commands.
[`7674b6`](https://github.com/sarowish/ytsub/commit/7674b6)

### Changed
- Use Inline Images Protocol for mlterm.
[`a4ebfa`](https://github.com/sarowish/ytsub/commit/a4ebfa)
- Display error indicator while importing.
[`04a23e`](https://github.com/sarowish/ytsub/commit/04a23e)
- Add left padding to help popup key labels.
[`1b8487`](https://github.com/sarowish/ytsub/commit/1b8487)
- Adjust popup window sizes
[`73130e`](https://github.com/sarowish/ytsub/commit/73130e)

### Fixed
- **Breaking:** Exit if there are errors in the config file instead of silently falling back to the default config.
[`ea6b83`](https://github.com/sarowish/ytsub/commit/ea6b83)
- Handle cell sizes with floating point numbers.
[`3a9dc4`](https://github.com/sarowish/ytsub/commit/3a9dc4)
- Don't divide by zero for fallback cell size detection.
[`648fb4`](https://github.com/sarowish/ytsub/commit/648fb4)
- Handle csv files with localized header names when importing subscriptions.
[`74f436`](https://github.com/sarowish/ytsub/commit/74f436)
- Fix imports for PipePipe.
[`39ff24`](https://github.com/sarowish/ytsub/commit/39ff24)
- Correctly set Invidious instance upon fetching.
[`7b2562`](https://github.com/sarowish/ytsub/commit/7b2562)
- Don't hang on terminal capability detection if the terminal doesn't respond.
[`da7c96`](https://github.com/sarowish/ytsub/commit/da7c96)
- Handle channels that don't exist or were removed while subscribing.
[`b3c0e9`](https://github.com/sarowish/ytsub/commit/b3c0e9)
- Don't render thumbnails on top of popup windows with kitty graphics protocol.
[`704d17`](https://github.com/sarowish/ytsub/commit/704d17)
- Correctly rerender images after they've been covered by popup windows.
[`cbc41f`](https://github.com/sarowish/ytsub/commit/cbc41f)
- Add missing help window key configuration.
[`bcd8d1`](https://github.com/sarowish/ytsub/commit/bcd8d1)

## [0.8.0] - 2026-03-16
### Added
- Add a command to load all videos for channels.
[`da0efe`](https://github.com/sarowish/ytsub/commit/da0efe)
- Add an option for original video title preference.
[`a20b20`](https://github.com/sarowish/ytsub/commit/a20b20)
- Add thumbnail support.
[`5a7733`](https://github.com/sarowish/ytsub/commit/5a7733)

### Changed
- Don't return immediately if there are new recent videos when getting more videos.
[`634c27`](https://github.com/sarowish/ytsub/commit/634c27)

### Fixed
- Check if there are new recent videos for the specified tab instead of the videos tab
when getting more videos.
[`3fb727`](https://github.com/sarowish/ytsub/commit/3fb727)
- Use Android VR client for player endpoint
[`198c40`](https://github.com/sarowish/ytsub/commit/198c40)

## [0.7.0] - 2025-10-21
### Added
- Show status messages related the video playing process.
[`de9cf6`](https://github.com/sarowish/ytsub/commit/de9cf6)
- Highlight new video indicators.
[`19ef92`](https://github.com/sarowish/ytsub/commit/19ef92)
- Add a command to load more videos for channels.
[`431917`](https://github.com/sarowish/ytsub/commit/431917)
- Automatically set Invidious instance when trying to open Invidous page in browser.
[`3b0e12`](https://github.com/sarowish/ytsub/commit/3b0e12)
- Update video title when refreshing if there is a change.
[`8fcc40`](https://github.com/sarowish/ytsub/commit/8fcc40)
- Show an indicator next to members only videos.
[`185c72`](https://github.com/sarowish/ytsub/commit/185c72)
- Separate videos, streams and shorts tabs.
[`62c17e`](https://github.com/sarowish/ytsub/commit/62c17e)
- Add an option for original audio track preference
[`a39c79`](https://github.com/sarowish/ytsub/commit/a39c79)

### Changed
- Reduce `tick_rate` default value to 10 milliseconds.
[`69ffd7`](https://github.com/sarowish/ytsub/commit/69ffd7)
- Change the constraint type of the `Channel` column to `Length` from `Percentage`.
[`b688f7`](https://github.com/sarowish/ytsub/commit/b688f7)
- Rename `play_videos` command to `play_using_ytdlp` and swap its default
key binding with `play_from_formats` command.
[`7776f3`](https://github.com/sarowish/ytsub/commit/7776f3)
- Change the default value of the `rss_threshold` option to 9999.
[`b54f5c`](https://github.com/sarowish/ytsub/commit/b54f5c)
- Use videos endpoint in the Invidious API to get the videos tab
[`07fdf6`](https://github.com/sarowish/ytsub/commit/07fdf6)
- Jump to the selected video when jumping with `jump_to_channel`.
[`69caf7`](https://github.com/sarowish/ytsub/commit/69caf7)

### Fixed
- Don't block when resolving channel ids.
[`f382a5`](https://github.com/sarowish/ytsub/commit/f382a5)
- Make buildable on non unix systems.
[`0853e6`](https://github.com/sarowish/ytsub/commit/0853e6)
- Add new videos in the correct order.
[`c221d7`](https://github.com/sarowish/ytsub/commit/c221d7)
- Preserve the order of videos videos when subscribing.
[`9860da`](https://github.com/sarowish/ytsub/commit/9860da)
- Ignore key release events.
[`419702`](https://github.com/sarowish/ytsub/commit/419702)
- Make the `video_quality` option in the config file optional.
[`ce79e9`](https://github.com/sarowish/ytsub/commit/ce79e9)
- Support extracting videos from `lockupViewModel`
[`f2d966`](https://github.com/sarowish/ytsub/commit/f2d966)

## [0.6.0] - 2025-06-29
### Added
- `esc` keybinding closes help and tag windows
[`ac35ee`](https://github.com/sarowish/ytsub/commit/ac35ee)
- Display a reason in the error message when the stream formats are not available for a video.
[`9e1ce2`](https://github.com/sarowish/ytsub/commit/9e1ce2)
- Don't generate instances file if there is no available Invidious instance.
[`9af0c4`](https://github.com/sarowish/ytsub/commit/9af0c4)
- Get chapter information for videos being played with `play_from_formats` command.
[`3d47fb`](https://github.com/sarowish/ytsub/commit/3d47fb)

### Changed
- Lower the displayed precision of elapsed time on refresh completion.
[`8dd27a`](https://github.com/sarowish/ytsub/commit/8dd27a)
- Reverse the list of audio formats.
[`2eaecb`](https://github.com/sarowish/ytsub/commit/2eaecb)

### Fixed
- Add missing value parsers to `database` and `instances` cli arguments.
[`80ffdf`](https://github.com/sarowish/ytsub/commit/80ffdf)
- Fix adaptive streams
[`4e4b12`](https://github.com/sarowish/ytsub/commit/4e4b12)
- Don't treat channels with no videos as nonexistent.
[`578f36`](https://github.com/sarowish/ytsub/commit/578f36)
- Do error handling for nonexistent channel handles when subscribing.
[`2fdbce`](https://github.com/sarowish/ytsub/commit/2fdbce)
- Apply the configurations for preferred video and audio codecs.
[`97449e`](https://github.com/sarowish/ytsub/commit/97449e)

## [0.5.0] - 2025-01-07
### Added
- Add a command to stream videos using formats
[`ffe7d1`](https://github.com/sarowish/ytsub/commit/ffe7d1)
- Resolve channel ID depending on the provided input while subscribing to a channel
[`7411b2`](https://github.com/sarowish/ytsub/commit/7411b2)

### Changed
- Make Local API the default.
[`d28a4c`](https://github.com/sarowish/ytsub/commit/d28a4c)

### Fixed
- Handle short forms in published texts.
[`547f6f`](https://github.com/sarowish/ytsub/commit/547f6f)
- Take help text into account while determining floating window height.
[`95c365`](https://github.com/sarowish/ytsub/commit/95c365)
- Get channel name from a different field.
[`b5bba5`](https://github.com/sarowish/ytsub/commit/b5bba5)
- Don't assume the channel being subscribed to has at least 4 tabs
[`9e3885`](https://github.com/sarowish/ytsub/commit/9e3885)
- Fall back to Local API if no Invidious instance can be set.
[`3c3058`](https://github.com/sarowish/ytsub/commit/3c3058)
- Check for tabs in the whole tabs array.
[`9abb22`](https://github.com/sarowish/ytsub/commit/9abb22)

## [0.4.0] - 2023-02-06
### Added
- Fetch instances from api.invidious.io after starting the tui.
[`b6236d`](https://github.com/sarowish/ytsub/commit/b6236d)
- Hide barely visable columns.
[`0637d7`](https://github.com/sarowish/ytsub/commit/0637d7)
- `O` key binding opens the channel or video Youtube page in browser.
[`4ae403`](https://github.com/sarowish/ytsub/commit/4ae403)
- Add Innertube API as an alternative.
[`c53db8`](https://github.com/sarowish/ytsub/commit/c53db8)
- Make channel refresh threshold and RSS threshold configurable.
[`db3e1c`](https://github.com/sarowish/ytsub/commit/db3e1c)

### Changed
- Change `modify channels` help text to `pick channels`
[`f7d456`](https://github.com/sarowish/ytsub/commit/f7d456)

### Fixed
- No longer crashes if no tag is selected when trying to modify channels of a tag.
[`3b6276`](https://github.com/sarowish/ytsub/commit/3b6276)
- Reload channels when a tag is deleted.
[`4a63ae`](https://github.com/sarowish/ytsub/commit/4a63ae)
- Don't automatically create config directory unless generating instances file.
[`6ce6ec`](https://github.com/sarowish/ytsub/commit/6ce6ec)
- Handle changes in Invidious API.
[`d9ef23`](https://github.com/sarowish/ytsub/commit/d9ef23)
- Ignore `refresh_threshold` when refreshing failed channels.
[`bc6bbe`](https://github.com/sarowish/ytsub/commit/bc6bbe)

## [0.3.1] - 2022-10-16
### Fixed
- After a channel is successfully refreshed, set its `last_refreshed` field.
[`f6a056a`](https://github.com/sarowish/ytsub/commit/f6a056a)

## [0.3.0] - 2022-10-16
### Added
- `D` key binding deletes the selected video from database.
[`83238bc`](https://github.com/sarowish/ytsub/commit/83238bc)
- Add import and export subcommands.
[`4f3e073`](https://github.com/sarowish/ytsub/commit/4f3e073)
- Classify some messages as warning.
[`9d88336`](https://github.com/sarowish/ytsub/commit/9d88336)
- Skip recently refreshed channels.
[`89f8528`](https://github.com/sarowish/ytsub/commit/89f8528)
- Group channels using tags.
[`3e57063`](https://github.com/sarowish/ytsub/commit/3e57063)
- Show warning if trying to subscribe to an already subscribed channel.
[`ea83acc`](https://github.com/sarowish/ytsub/commit/ea83acc)

### Changed
- Ignore case when sorting channels list
[`4e08381`](https://github.com/sarowish/ytsub/commit/4e08381)
- Use rss if the number of channels exceeds 125.
[`0bbca1d`](https://github.com/sarowish/ytsub/commit/0bbca1d)

### Fixed
- Mark new videos correctly.
[`d91ce4e`](https://github.com/sarowish/ytsub/commit/d91ce4e)

### Deprecated
- Deprecate `--tick-rate`, `--request-timeout` and `--highlight-symbol` cli arguments.
[`1fd5678`](https://github.com/sarowish/ytsub/commit/1fd5678)

## [0.2.0] - 2022-05-31
### Added
- Make theme, key bindings and options configurable through a configuration file.
[`8688fb5`](https://github.com/sarowish/ytsub/commit/8688fb5)
- `ctrl+h` opens a help window that shows the key bindings.
[`c418969`](https://github.com/sarowish/ytsub/commit/c418969)

### Changed
- `o` key binding opens the channel page in browser if the channels is the selected block.
[`2dc1e7c`](https://github.com/sarowish/ytsub/commit/2dc1e7c)

### Fixed
- Reset the terminal properly when the app panics or an error is propagated
[`041aa75`](https://github.com/sarowish/ytsub/commit/041aa75)
- Don't show an incorrect error message after aborting from search and trying to repeat the latest search.
[`7e171cd`](https://github.com/sarowish/ytsub/commit/7e171cd)

## [0.1.1] - 2022-05-13
### Fixed
- Enable foreign key constraints in case they are disabled by default.
[`029dc0c`](https://github.com/sarowish/ytsub/commit/029dc0c)
