---@meta island.media

---@alias IslandMediaStatus "closed"|"opened"|"changing"|"stopped"|"playing"|"paused"

---@class IslandMediaState
---@field session_id string # Opaque control target; may change with the track ID, local player or SMTC session. Do not persist.
---@field is_local_session boolean # True only for standalone local playback. SMTC stays false even with local controls.
---@field app_id string
---@field netease_id? string # Decimal NetEase track ID from the loaded resource or enhanced session.
---@field title string
---@field artist string
---@field album string
---@field status IslandMediaStatus
---@field playing boolean
---@field is_video boolean # True when the player identifies the media as video.
---@field supports_local_lyrics boolean # The player has a local lyrics adapter. A cache hit is not guaranteed.
---@field lyric_line? string # Current line supplied by the player, independent of track identity and duration.
---@field cover? string # Encoded image bytes for ui.image { bytes = ... }.
---@field cover_url? string # Optional HTTPS thumbnail URL for this track when cover bytes are absent.
---@field position number # Elapsed playback position in nonnegative seconds.
---@field duration number # Track duration in nonnegative seconds, 0 when unknown.
---@field playback_rate number # Media seconds per real second; 0 while paused or buffering.
---@field can_play boolean
---@field can_pause boolean
---@field can_toggle boolean # SMTC or local play/pause toggle, independent of can_play and can_pause.
---@field can_next boolean
---@field can_previous boolean
---@field supports_like boolean # QQ Music and Soda Music audio sessions, or local NetEase playback. The control may be temporarily unavailable.
---@field can_like boolean # Independent of seek support. False while waiting for Soda Music to confirm a toggle.
---@field liked? boolean # True if liked, false if unliked; nil when unknown. Read back from the player.
---@field like_error? string # Failure to dispatch a queued toggle for this track, on the next watch update.
---@field can_seek boolean # Native seek or a local target. QQ Music's fallback requires its visible, non-minimized player window.

---@class IslandMediaOutput
---@field id string # Opaque default playback endpoint ID.
---@field volume number # Master volume in [0, 1], zero while muted.
---@field peak number # Output peak in [0, 1], zero if silent or unavailable.
---@field bands? number[] # Seven relative levels in [0, 1], bass to treble, when loopback is active.

---@class IslandMedia
---@field current fun(): IslandMediaState?, string? # Prefers playing music from adapted players over other SMTC sessions. Nil without an error if no media is available.
---@field watch fun(event?: string): IslandSubscription?, string? # Posts event (default "island.media") when state changes. Brief music transitions are coalesced before switching to another source.
---@field play fun(state: IslandMediaState): boolean, string?
---@field pause fun(state: IslandMediaState): boolean, string?
---@field toggle fun(state: IslandMediaState): boolean, string?
---@field next fun(state: IslandMediaState): boolean, string?
---@field previous fun(state: IslandMediaState): boolean, string?
---@field like fun(state: IslandMediaState): boolean, string? # With an active watch Soda Music queues one toggle, and QQ Music handles the matching removal prompt. Read liked on updates.
---@field seek fun(state: IslandMediaState, seconds: number): boolean, string? # Request [0, duration]; watch for the actual position.
---@field output fun(analyze?: boolean): IslandMediaOutput?, string? # True samples loopback, false stops it, omitted reads volume and peak only.
---@field set_volume fun(id: string, level: number): IslandMediaOutput?, string? # Set [0, 1] only if id is still the default; positive values unmute.
local media = {}

---Post full UTF-8 LRC or "" to event asynchronously. Soda Music checks its local cache first.
---QQ Music sessions try their own online catalog first.
---Replaces the previous lookup; pass nil to cancel.
---@overload fun(state: nil): boolean
---@param state IslandMediaState
---@param event string
---@param online? boolean # Allow online matching after a local miss (default true). Pass false for local only.
---@return boolean? ok, string? err
function media.lyrics(state, event, online) end

return media
