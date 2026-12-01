"use strict";

(() => {
  function shihabGetSafePostOrigin() {
    try {
      return /^https?:\/\//i.test(location.origin) ? location.origin : "*";
    } catch (_) {
      return "*";
    }
  }

  if (window.__shihabMehediPageHookInstalled) {
    try {
      window.postMessage({ __shihabMehediContentPing: true }, shihabGetSafePostOrigin());
    } catch (_) {}
    return;
  }
  window.__shihabMehediPageHookInstalled = true;

  const SHIHAB_UTF8_DECODER = new TextDecoder("utf-8", { fatal: false });
  const SHIHAB_PAGE_HOST_LOWER = (() => {
    try { return String(location.hostname || "").toLowerCase(); } catch (_) { return ""; }
  })();
  const SHIHAB_IS_META_HOST = /(?:^|\.)(?:facebook\.com|fb\.watch|instagram\.com|messenger\.com|threads\.net)$/i.test(SHIHAB_PAGE_HOST_LOWER);
  const SHIHAB_IS_KNOWN_VIDEO_PLATFORM_HOST = /(?:^|\.)(?:youtube\.com|youtu\.be|youtube-nocookie\.com|facebook\.com|fb\.watch|instagram\.com|messenger\.com|threads\.net|x\.com|twitter\.com|linkedin\.com|tiktok\.com|vimeo\.com|reddit\.com|dailymotion\.com|twitch\.tv|bilibili\.com|rumble\.com|kick\.com|loom\.com|wistia\.com|wistia\.net|jwplatform\.com|jwplayer\.com|brightcove\.com|brightcove\.net)$/i.test(SHIHAB_PAGE_HOST_LOWER);
  const SHIHAB_GENERIC_JSON_VIDEO_URL_RX = /graphql|player|video|stream|manifest|playlist|config|vimeo|media|vod|clip/i;
  const MEHEDI_FB_PROGRESSIVE_FIELDS = [
    { shihabField: "browser_native_hd_url", mehediRes: "720p" },
    { shihabField: "playable_url_quality_hd", mehediRes: "720p" },
    { shihabField: "hd_src_no_ratelimit", mehediRes: "720p" },
    { shihabField: "hd_src", mehediRes: "720p" },
    { shihabField: "browser_native_sd_url", mehediRes: "480p" },
    { shihabField: "playable_url", mehediRes: "480p" },
    { shihabField: "sd_src_no_ratelimit", mehediRes: "480p" },
    { shihabField: "sd_src", mehediRes: "480p" }
  ];

  let mehediNextVideoUidSeq = 1;
  let shihabHasMediaSource = false;
  let shihabLastNewSliceIndexedAtMs = 0;
  const mehediTopOrigFetch = typeof window.fetch === "function" ? window.fetch.bind(window) : null;
  const shihabMediaSourceToBlobUrl = new WeakMap();
  const shihabMediaSourceToVideoUid = new WeakMap();
  const mehediSourceBufferMeta = new WeakMap();
  const shihabPointerOverCooldownMap = new WeakMap();
  const shihabIndexedMediaUrls = new Map();
  const shihabRecentFetchedSlices = [];
  const shihabChunkHashToStreamUrl = new Map();
  const mehediEmittedManifestKeys = new Set();
  const shihabMediaUrlToGroupKey = new Map();
  const shihabVariantUrlToMasterInfo = new Map();
  const shihabSegmentPathToPlaylistUrl = new Map();
  const mehediRecentManifestPayloads = [];
  const shihabRecentBlobBindings = new Map();
  const shihabVideoUidRefMap = new Map();
  let mehediLastKnownHookHref = location.href;

  function shihabMarkEmittedManifestKey(mehediKey) {
    if (!mehediKey) return;
    mehediEmittedManifestKeys.add(mehediKey);
    if (mehediEmittedManifestKeys.size > 500) {
      const shihabOldest = mehediEmittedManifestKeys.keys().next().value;
      mehediEmittedManifestKeys.delete(shihabOldest);
    }
  }

  function shihabResetHookNavigationCachesIfChanged() {
    if (location.href !== mehediLastKnownHookHref) {
      mehediLastKnownHookHref = location.href;
      mehediEmittedManifestKeys.clear();
      mehediRecentManifestPayloads.length = 0;
      shihabRecentBlobBindings.clear();
      shihabIndexedMediaUrls.clear();
    }
  }

  function shihabGetSafeHttpReferer() {
    if (location.href && /^https?:\/\//i.test(location.href)) return location.href;
    if (document.referrer && /^https?:\/\//i.test(document.referrer)) return document.referrer;
    return "";
  }

  function shihabGetSafeHttpOrigin() {
    if (location.origin && /^https?:\/\//i.test(location.origin)) return location.origin;
    if (document.referrer && /^https?:\/\//i.test(document.referrer)) {
      try {
        const shihabRefOrg = new URL(document.referrer).origin;
        if (/^https?:\/\//i.test(shihabRefOrg)) return shihabRefOrg;
      } catch (_) {}
    }
    return "";
  }

  function shihabIsHlsManifestEncryptedHook(mehediHlsText) {
    if (!mehediHlsText || typeof mehediHlsText !== "string") return false;
    const shihabLines = mehediHlsText.split(/\r?\n/);
    for (let mehediI = 0; mehediI < shihabLines.length; mehediI++) {
      const shihabL = shihabLines[mehediI].trim();
      if (/^#EXT-X-(?:SESSION-)?KEY:/i.test(shihabL)) {
        if (!/\bMETHOD=NONE\b/i.test(shihabL)) return true;
      }
    }
    return false;
  }

  const SHIHAB_HOOK_EPHEMERAL_HLS_PARAMS = new Set([
    "token", "sig", "signature", "exp", "expires", "hdnts", "hdnea",
    "t", "ts", "timestamp", "auth", "key", "hash", "nonce", "_", "cb"
  ]);

  function shihabCanonicalHlsGroupKeyUrl(mehediRawUrl) {
    if (!mehediRawUrl) return "";
    try {
      const shihabU = new URL(mehediRawUrl, location.href);
      for (const mehediK of Array.from(shihabU.searchParams.keys())) {
        if (SHIHAB_HOOK_EPHEMERAL_HLS_PARAMS.has(mehediK.toLowerCase())) {
          shihabU.searchParams.delete(mehediK);
        }
      }
      shihabU.hash = "";
      return shihabU.toString();
    } catch (_) {
      return String(mehediRawUrl).split("#")[0];
    }
  }

  function mehediSetBoundedMap(shihabMap, mehediKey, shihabVal, mehediMax) {
    if (!mehediKey) return;
    shihabMap.set(mehediKey, shihabVal);
    if (shihabMap.size > mehediMax) {
      const shihabFirst = shihabMap.keys().next().value;
      shihabMap.delete(shihabFirst);
    }
  }

  function shihabCollectVideosDeepHook(mehediRoot, shihabOut) {
    const shihabList = shihabOut || [];
    const mehediNode = mehediRoot || document;
    try {
      const mehediVids = mehediNode.querySelectorAll("video");
      for (let shihabI = 0; shihabI < mehediVids.length; shihabI++) {
        shihabList.push(mehediVids[shihabI]);
      }
      // Check common Web Component video player hosts without full-DOM '*' scanning unless needed
      const mehediKnownShadowHosts = mehediNode.querySelectorAll(
        "shreddit-player, shreddit-player-2, video-player, media-player, mux-player, vimeo-player, videojs-player, ytd-player, amp-video, faceplate-video, brightcove-player, jw-player, plyr-player"
      );
      for (let mehediJ = 0; mehediJ < mehediKnownShadowHosts.length; mehediJ++) {
        if (mehediKnownShadowHosts[mehediJ].shadowRoot) {
          shihabCollectVideosDeepHook(mehediKnownShadowHosts[mehediJ].shadowRoot, shihabList);
        }
      }
    } catch (_) {}
    return shihabList;
  }

  function shihabFindVideoByUidDeepHook(mehediUid) {
    if (!mehediUid) return null;
    const shihabCached = shihabVideoUidRefMap.get(mehediUid);
    if (shihabCached) {
      const mehediEl = typeof shihabCached.deref === "function" ? shihabCached.deref() : shihabCached;
      if (mehediEl && mehediEl.isConnected) return mehediEl;
      shihabVideoUidRefMap.delete(mehediUid);
    }
    try {
      const shihabDirect = document.querySelector(`video[data-shihab-vid-uid="${CSS.escape(mehediUid)}"]`);
      if (shihabDirect) return shihabDirect;
    } catch (_) {}
    const shihabAll = shihabCollectVideosDeepHook(document, []);
    for (let mehediI = 0; mehediI < shihabAll.length; mehediI++) {
      if (shihabAll[mehediI] && shihabAll[mehediI].dataset && shihabAll[mehediI].dataset.shihabVidUid === mehediUid) {
        return shihabAll[mehediI];
      }
    }
    return null;
  }

  function shihabExtractUrlPathKey(mehediRawUrl) {
    if (!mehediRawUrl) return "";
    try {
      const shihabU = new URL(mehediRawUrl, location.href);
      return shihabU.origin + shihabU.pathname;
    } catch (_) {
      return String(mehediRawUrl).split("?")[0].split("#")[0];
    }
  }

  function shihabEnsureVideoUidOnElement(mehediVidEl) {
    if (!mehediVidEl || mehediVidEl.tagName !== "VIDEO") return "";
    if (!mehediVidEl.dataset.shihabVidUid) {
      mehediVidEl.dataset.shihabVidUid = "shihab_vid_" + (mehediNextVideoUidSeq++) + "_" + Math.random().toString(36).slice(2, 7);
    }
    const shihabUid = mehediVidEl.dataset.shihabVidUid;
    mehediSetBoundedMap(shihabVideoUidRefMap, shihabUid, typeof WeakRef === "function" ? new WeakRef(mehediVidEl) : mehediVidEl, 120);
    return shihabUid;
  }

  function shihabFnv1aStringHash(mehediStr) {
    let shihabH = 0x811c9dc5;
    const mehediS = String(mehediStr || "");
    for (let shihabI = 0; shihabI < mehediS.length; shihabI++) {
      shihabH ^= mehediS.charCodeAt(shihabI);
      shihabH = Math.imul(shihabH, 0x01000193) >>> 0;
    }
    return shihabH.toString(16);
  }

  function shihabFnv1aHashSlice(mehediBytes, shihabStart, mehediLen, shihabPrefix) {
    if (!mehediBytes || mehediBytes.byteLength < shihabStart + 16) return "";
    const shihabEnd = Math.min(mehediBytes.byteLength, shihabStart + mehediLen);
    let mehediHash = 0x811c9dc5;
    for (let shihabI = shihabStart; shihabI < shihabEnd; shihabI++) {
      mehediHash ^= mehediBytes[shihabI];
      mehediHash = Math.imul(mehediHash, 0x01000193) >>> 0;
    }
    return `${shihabPrefix || shihabStart}:${shihabEnd - shihabStart}:${mehediHash.toString(16)}`;
  }

  // Compute FNV-1a signatures both at start offsets AND at ISO-BMFF ftyp/moof box boundaries
  // so sliced DASH sub-segments passed into SourceBuffer.appendBuffer match 100% accurately!
  function shihabComputeMediaChunkSignatures(mehediRawBuf) {
    const shihabSigs = [];
    if (!mehediRawBuf) return shihabSigs;
    let mehediUint8 = null;
    const SHIHAB_SCAN_MAX = 196608;
    if (mehediRawBuf instanceof Uint8Array) {
      mehediUint8 = mehediRawBuf.byteLength > SHIHAB_SCAN_MAX
        ? mehediRawBuf.subarray(0, SHIHAB_SCAN_MAX)
        : mehediRawBuf;
    } else if (ArrayBuffer.isView(mehediRawBuf)) {
      mehediUint8 = new Uint8Array(
        mehediRawBuf.buffer,
        mehediRawBuf.byteOffset,
        Math.min(SHIHAB_SCAN_MAX, mehediRawBuf.byteLength)
      );
    } else if (mehediRawBuf instanceof ArrayBuffer) {
      mehediUint8 = new Uint8Array(mehediRawBuf, 0, Math.min(SHIHAB_SCAN_MAX, mehediRawBuf.byteLength));
    }
    if (!mehediUint8 || mehediUint8.byteLength < 28) return shihabSigs;

    const shihabSig0 = shihabFnv1aHashSlice(mehediUint8, 0, 48, "s0");
    const mehediSig8 = shihabFnv1aHashSlice(mehediUint8, 8, 48, "s8");
    const shihabSig24 = shihabFnv1aHashSlice(mehediUint8, 24, 64, "s24");
    if (shihabSig0) shihabSigs.push(shihabSig0);
    if (mehediSig8) shihabSigs.push(mehediSig8);
    if (shihabSig24) shihabSigs.push(shihabSig24);

    // Scan for ISO-BMFF ftyp (0x66 0x74 0x79 0x70) and moof (0x6D 0x6F 0x6F 0x66) box headers
    let mehediBoxMatches = 0;
    const shihabLim = mehediUint8.byteLength - 40;
    for (let mehediPos = 4; mehediPos <= shihabLim && mehediBoxMatches < 6; mehediPos++) {
      const shihabB0 = mehediUint8[mehediPos];
      if (shihabB0 === 0x6d) {
        if (
          mehediUint8[mehediPos + 1] === 0x6f &&
          mehediUint8[mehediPos + 2] === 0x6f &&
          mehediUint8[mehediPos + 3] === 0x66
        ) {
          const shihabMoofSig = shihabFnv1aHashSlice(mehediUint8, mehediPos - 4, 36, "moof");
          if (shihabMoofSig) {
            shihabSigs.push(shihabMoofSig);
            mehediBoxMatches++;
            mehediPos += 32;
          }
        }
      } else if (shihabB0 === 0x66) {
        if (
          mehediUint8[mehediPos + 1] === 0x74 &&
          mehediUint8[mehediPos + 2] === 0x79 &&
          mehediUint8[mehediPos + 3] === 0x70
        ) {
          const mehediFtypSig = shihabFnv1aHashSlice(mehediUint8, mehediPos - 4, 28, "ftyp");
          if (mehediFtypSig) {
            shihabSigs.push(mehediFtypSig);
            mehediBoxMatches++;
            mehediPos += 24;
          }
        }
      }
    }

    return shihabSigs;
  }

  function shihabCanIndexMediaUrlForMse(shihabRawUrl, shihabContentType) {
    if (!shihabHasMediaSource && !SHIHAB_IS_META_HOST) return false;
    const shihabClean = mehediNormalizeHookMediaUrl(shihabRawUrl);
    if (!shihabClean || !shihabLooksLikeMediaSliceUrl(shihabClean, shihabContentType)) return false;
    const shihabParentPlaylist = mehediResolvePlaylistParentForSegment(shihabClean);
    const mehediEffectiveUrl = shihabParentPlaylist || shihabClean;
    return (shihabIndexedMediaUrls.get(mehediEffectiveUrl) || 0) < 6;
  }

  function mehediIndexChunkBytesForUrl(shihabRawUrl, mehediBytes, shihabContentType) {
    const shihabClean = mehediNormalizeHookMediaUrl(shihabRawUrl);
    if (!shihabClean || !shihabLooksLikeMediaSliceUrl(shihabClean, shihabContentType)) return;
    const shihabParentPlaylist = mehediResolvePlaylistParentForSegment(shihabClean);
    const mehediEffectiveUrl = shihabParentPlaylist || shihabClean;
    const mehediPrevCount = shihabIndexedMediaUrls.get(mehediEffectiveUrl) || 0;
    if (mehediPrevCount >= 6) return;
    const mehediSigs = shihabComputeMediaChunkSignatures(mehediBytes);
    if (mehediSigs.length === 0) return;
    let shihabAddedNew = false;
    for (const shihabSig of mehediSigs) {
      if (!shihabChunkHashToStreamUrl.has(shihabSig)) {
        shihabAddedNew = true;
      }
      shihabChunkHashToStreamUrl.set(shihabSig, mehediEffectiveUrl);
      if (shihabChunkHashToStreamUrl.size > 2400) {
        const mehediOldestKey = shihabChunkHashToStreamUrl.keys().next().value;
        shihabChunkHashToStreamUrl.delete(mehediOldestKey);
      }
    }
    // Refresh LRU order & cap shihabIndexedMediaUrls at 400
    shihabIndexedMediaUrls.delete(mehediEffectiveUrl);
    shihabIndexedMediaUrls.set(mehediEffectiveUrl, mehediPrevCount + 1);
    if (shihabIndexedMediaUrls.size > 400) {
      const shihabOldestIdxUrl = shihabIndexedMediaUrls.keys().next().value;
      shihabIndexedMediaUrls.delete(shihabOldestIdxUrl);
    }
    if (shihabAddedNew) {
      shihabLastNewSliceIndexedAtMs = Date.now();
    }
  }

  const SHIHAB_HOOK_SLICE_STRIP_PARAMS = new Set(["bytestart", "byteend", "alr"]);
  const SHIHAB_MAX_MEDIA_URL_GROUP_MAP = 400;
  const SHIHAB_EFG_RX_XPV = /"xpv_asset_id"\s*:\s*(?:"(\d{5,})"|(\d{5,}))/;
  const SHIHAB_EFG_RX_XPV_OVR = /"xpv_asset_override_id"\s*:\s*(?:"(\d{5,})"|(\d{5,}))/;
  const SHIHAB_EFG_RX_VID = /"video_id"\s*:\s*(?:"(\d{5,})"|(\d{5,}))/;
  const SHIHAB_EFG_RX_MEDIA = /"media_id"\s*:\s*(?:"(\d{5,})"|(\d{5,}))/;
  const SHIHAB_EFG_RX_AST = /"asset_id"\s*:\s*(?:"(\d{5,})"|(\d{5,}))/;
  const SHIHAB_EFG_RX_UNIFIED = /"unified_asset_id"\s*:\s*(?:"(\d{5,})"|(\d{5,}))/;

  function shihabMatchEfgNumRx(mehediStr, shihabRx) {
    const shihabM = mehediStr.match(shihabRx);
    return shihabM ? (shihabM[1] || shihabM[2] || "") : "";
  }

  function shihabStripHookQueryParamsRaw(shihabRawSearch, mehediStripSet) {
    if (!shihabRawSearch || shihabRawSearch.length <= 1) return shihabRawSearch || "";
    const shihabParts = shihabRawSearch.slice(1).split("&");
    const mehediKept = [];
    let shihabChanged = false;
    for (let i = 0; i < shihabParts.length; i++) {
      const shihabSeg = shihabParts[i];
      if (!shihabSeg) continue;
      const mehediEq = shihabSeg.indexOf("=");
      const shihabKey = mehediEq >= 0 ? shihabSeg.slice(0, mehediEq) : shihabSeg;
      if (mehediStripSet.has(shihabKey)) {
        shihabChanged = true;
        continue;
      }
      mehediKept.push(shihabSeg);
    }
    if (!shihabChanged) return shihabRawSearch;
    return mehediKept.length > 0 ? "?" + mehediKept.join("&") : "";
  }

  // Extract authoritative per-video asset IDs from efg=<base64_json> or YouTube docid (preserving 64-bit integer precision!)
  function mehediExtractEfgIds(shihabCleanUrl) {
    const shihabAltSet = new Set();
    let mehediCanonicalGroup = "";
    if (!shihabCleanUrl) return { mehediCanonicalGroup, shihabAltIds: [] };
    try {
      const shihabParsed = new URL(shihabCleanUrl, location.href);
      if (shihabParsed.hostname.includes("googlevideo.com") || shihabParsed.pathname.includes("/videoplayback")) {
        const mehediDocId = shihabParsed.searchParams.get("docid") || "";
        if (mehediDocId) {
          mehediCanonicalGroup = `yt:${mehediDocId}`;
          shihabAltSet.add(mehediDocId);
          shihabAltSet.add(mehediCanonicalGroup);
          return { mehediCanonicalGroup, shihabAltIds: Array.from(shihabAltSet) };
        }
      }

      const shihabEfg = shihabParsed.searchParams.get("efg");
      if (shihabEfg) {
        let shihabEfgStr = shihabEfg.trim();
        if (shihabEfgStr.includes("%")) {
          try { shihabEfgStr = decodeURIComponent(shihabEfgStr); } catch (_) {}
        }
        const mehediB64 = shihabEfgStr.replace(/ /g, "+").replace(/-/g, "+").replace(/_/g, "/").replace(/\s+/g, "");
        const shihabPad = mehediB64 + "=".repeat((4 - (mehediB64.length % 4)) % 4);
        const mehediDecodedStr = atob(shihabPad);
        let mehediJson = null;
        try { mehediJson = JSON.parse(mehediDecodedStr); } catch (_) {}
        const shihabXpv = shihabMatchEfgNumRx(mehediDecodedStr, SHIHAB_EFG_RX_XPV) || shihabMatchEfgNumRx(mehediDecodedStr, SHIHAB_EFG_RX_XPV_OVR) || (mehediJson && mehediJson.xpv_asset_id ? String(mehediJson.xpv_asset_id) : "");
        const mehediVid = shihabMatchEfgNumRx(mehediDecodedStr, SHIHAB_EFG_RX_VID) || shihabMatchEfgNumRx(mehediDecodedStr, SHIHAB_EFG_RX_MEDIA) || (mehediJson && mehediJson.video_id ? String(mehediJson.video_id) : "");
        const shihabAst = shihabMatchEfgNumRx(mehediDecodedStr, SHIHAB_EFG_RX_AST) || shihabMatchEfgNumRx(mehediDecodedStr, SHIHAB_EFG_RX_UNIFIED) || (mehediJson && mehediJson.asset_id ? String(mehediJson.asset_id) : "");

        if (shihabXpv) {
          mehediCanonicalGroup = `asset:${shihabXpv}`;
          shihabAltSet.add(shihabXpv);
          shihabAltSet.add(mehediCanonicalGroup);
        }
        if (mehediVid) {
          if (!mehediCanonicalGroup) mehediCanonicalGroup = `vid:${mehediVid}`;
          shihabAltSet.add(mehediVid);
          shihabAltSet.add(`vid:${mehediVid}`);
        }
        if (shihabAst) {
          if (!mehediCanonicalGroup) mehediCanonicalGroup = `asset:${shihabAst}`;
          shihabAltSet.add(shihabAst);
          shihabAltSet.add(`asset:${shihabAst}`);
        }
      }
    } catch (_) {}
    return {
      mehediCanonicalGroup,
      shihabAltIds: Array.from(shihabAltSet)
    };
  }

  function shihabMergeHookStreamItemDefensively(shihabOld, shihabNew) {
    if (!shihabOld) return shihabNew;
    if (!shihabNew) return shihabOld;
    const mehediKeepRole =
      (shihabOld.mehediTrackRole === "video_only" || shihabOld.mehediTrackRole === "audio") &&
      (!shihabNew.mehediTrackRole || shihabNew.mehediTrackRole === "progressive")
        ? shihabOld.mehediTrackRole
        : (shihabNew.mehediTrackRole || shihabOld.mehediTrackRole || "");
    const shihabMergedAlts = Array.from(new Set([
      ...(Array.isArray(shihabOld.mehediAltIds) ? shihabOld.mehediAltIds : []),
      ...(Array.isArray(shihabNew.mehediAltIds) ? shihabNew.mehediAltIds : [])
    ].filter(Boolean)));
    return {
      ...shihabOld,
      ...shihabNew,
      mehediMimeType: shihabNew.mehediMimeType || shihabOld.mehediMimeType || "",
      shihabCodecs: shihabNew.shihabCodecs || shihabOld.shihabCodecs || "",
      mehediTrackRole: mehediKeepRole,
      shihabWidth: Math.max(Number(shihabOld.shihabWidth || 0), Number(shihabNew.shihabWidth || 0)),
      mehediHeight: Math.max(Number(shihabOld.mehediHeight || 0), Number(shihabNew.mehediHeight || 0)),
      shihabResolution: shihabNew.shihabResolution || shihabOld.shihabResolution || "",
      mehediBandwidth: Math.max(Number(shihabOld.mehediBandwidth || 0), Number(shihabNew.mehediBandwidth || 0)),
      shihabSizeBytes: Math.max(Number(shihabOld.shihabSizeBytes || -1), Number(shihabNew.shihabSizeBytes || -1)),
      mehediDurationSec: Math.max(Number(shihabOld.mehediDurationSec || 0), Number(shihabNew.mehediDurationSec || 0)),
      shihabGroupKey: shihabOld.shihabGroupKey || shihabNew.shihabGroupKey || "",
      mehediShortcode: shihabNew.mehediShortcode || shihabOld.mehediShortcode || "",
      mehediAltIds: shihabMergedAlts,
      shihabTitleHint: shihabNew.shihabTitleHint || shihabOld.shihabTitleHint || ""
    };
  }

  function shihabPostToContentBridge(mehediKind, shihabPayload) {
    try {
      if (mehediKind === "mehedi_manifest_streams" && shihabPayload && Array.isArray(shihabPayload.shihabStreams) && shihabPayload.shihabStreams.length > 0) {
        const shihabGrpKey = String(shihabPayload.mehediGroupKey || "");
        const mehediReplayIdx = shihabGrpKey
          ? mehediRecentManifestPayloads.findIndex((mehediP) => mehediP && mehediP.mehediGroupKey === shihabGrpKey)
          : -1;
        if (mehediReplayIdx >= 0) {
          // Defensively merge DASH + progressive streams under the same groupKey & refresh LRU order!
          const shihabPrevP = mehediRecentManifestPayloads[mehediReplayIdx];
          const mehediByUrl = new Map();
          for (const shihabOldS of (shihabPrevP.shihabStreams || [])) {
            if (shihabOldS && shihabOldS.shihabUrl) mehediByUrl.set(shihabOldS.shihabUrl, shihabOldS);
          }
          for (const shihabNewS of shihabPayload.shihabStreams) {
            if (shihabNewS && shihabNewS.shihabUrl) {
              const shihabOld = mehediByUrl.get(shihabNewS.shihabUrl);
              mehediByUrl.set(shihabNewS.shihabUrl, shihabMergeHookStreamItemDefensively(shihabOld, shihabNewS));
            }
          }
          const shihabMergedAlts = Array.from(new Set([
            ...(Array.isArray(shihabPrevP.mehediAltIds) ? shihabPrevP.mehediAltIds : []),
            ...(Array.isArray(shihabPayload.mehediAltIds) ? shihabPayload.mehediAltIds : [])
          ].filter(Boolean)));
          const mehediMergedTitle = shihabPayload.mehediTitleHint || shihabPrevP.mehediTitleHint || "";
          const mehediUpdated = {
            shihabStreams: Array.from(mehediByUrl.values()),
            mehediGroupKey: shihabGrpKey,
            shihabShortcode: shihabPayload.shihabShortcode || shihabPrevP.shihabShortcode || "",
            mehediAltIds: shihabMergedAlts,
            mehediTitleHint: mehediMergedTitle
          };
          mehediRecentManifestPayloads.splice(mehediReplayIdx, 1);
          mehediRecentManifestPayloads.push(mehediUpdated);
        } else {
          mehediRecentManifestPayloads.push(shihabPayload);
          if (mehediRecentManifestPayloads.length > 96) {
            mehediRecentManifestPayloads.shift();
          }
        }
      } else if (mehediKind === "shihab_mse_blob_binding" && shihabPayload && shihabPayload.shihabBlobUrl && shihabPayload.mehediStreamUrl) {
        const shihabBindKey = `${shihabPayload.shihabBlobUrl}|${shihabPayload.mehediStreamUrl}`;
        mehediSetBoundedMap(shihabRecentBlobBindings, shihabBindKey, shihabPayload, 160);
      }
      window.postMessage(
        {
          __shihabMehediPageHook: true,
          mehediKind,
          shihabPayload
        },
        shihabGetSafePostOrigin()
      );
    } catch (_) {}
  }

  function mehediNormalizeHookMediaUrl(shihabRawUrl) {
    if (!shihabRawUrl || typeof shihabRawUrl !== "string") return "";
    try {
      const mehediUrlObj = new URL(shihabRawUrl, location.href);
      if (mehediUrlObj.protocol !== "http:" && mehediUrlObj.protocol !== "https:") {
        return "";
      }
      const shihabHostLower = (mehediUrlObj.hostname || "").toLowerCase();
      const mehediIsGv = shihabHostLower.endsWith(".googlevideo.com") || mehediUrlObj.pathname.includes("/videoplayback");
      const shihabIsFbIg =
        mehediUrlObj.searchParams.has("efg") ||
        shihabHostLower.includes("fbcdn.net") ||
        shihabHostLower.includes("cdninstagram.com");

      if (mehediIsGv || shihabIsFbIg) {
        // Strip byte-slice query params without forcing URLSearchParams to re-encode `efg=...==` into `%3D%3D`!
        const shihabStripped = shihabStripHookQueryParamsRaw(mehediUrlObj.search, SHIHAB_HOOK_SLICE_STRIP_PARAMS);
        if (shihabStripped !== mehediUrlObj.search) {
          mehediUrlObj.search = shihabStripped;
        }
      }
      if (mehediIsGv) {
        const mehediGvStrip = new Set(["rn", "rbuf"]);
        if (mehediUrlObj.searchParams.has("range")) {
          const mehediSparams = (mehediUrlObj.searchParams.get("sparams") || "").split(",");
          if (!mehediSparams.includes("range")) {
            mehediGvStrip.add("range");
          }
        }
        const shihabGvStripped = shihabStripHookQueryParamsRaw(mehediUrlObj.search, mehediGvStrip);
        if (shihabGvStripped !== mehediUrlObj.search) {
          mehediUrlObj.search = shihabGvStripped;
        }
      }
      return mehediUrlObj.toString();
    } catch (_) {
      return "";
    }
  }

  function shihabIsPoisonedYouTubeWebUrl(mehediRawUrl) {
    if (!mehediRawUrl || typeof mehediRawUrl !== "string") return false;
    try {
      const shihabU = new URL(mehediRawUrl, location.href);
      const mehediH = (shihabU.hostname || "").toLowerCase();
      if (!mehediH.endsWith(".googlevideo.com") && mehediH !== "googlevideo.com") return false;
      const shihabClient = (shihabU.searchParams.get("c") || "").toUpperCase();
      if (
        shihabClient === "WEB" ||
        shihabClient === "MWEB" ||
        shihabClient === "WEB_REMIX" ||
        shihabClient === "WEB_CREATOR" ||
        shihabClient === "TVHTML5"
      ) {
        return true;
      }
      if (shihabU.searchParams.has("siu") || shihabU.searchParams.has("sabr") || shihabU.searchParams.has("ump")) {
        return true;
      }
    } catch (_) {}
    return false;
  }

  function shihabLooksLikeMediaSliceUrl(mehediUrl, shihabContentType) {
    if (!mehediUrl) return false;
    if (shihabIsPoisonedYouTubeWebUrl(mehediUrl)) return false;
    const shihabLower = String(mehediUrl).toLowerCase();
    if (shihabLower.includes("ump=1") || shihabLower.includes("sabr=1")) return false;
    const mehediCt = String(shihabContentType || "").toLowerCase();
    // Explicitly reject images, fonts, stylesheets, scripts, subtitles, and thumbnail/poster/sprite URLs (FB/IG images carry ?efg=!)
    if (
      mehediCt.startsWith("image/") ||
      mehediCt.startsWith("font/") ||
      mehediCt.includes("text/css") ||
      mehediCt.includes("text/html") ||
      mehediCt.includes("javascript") ||
      mehediCt.includes("text/vtt")
    ) {
      return false;
    }
    if (
      /\.(jpe?g|png|webp|gif|avif|svg|ico|css|js|mjs|vtt|srt|woff2?|ttf|otf)(\?|#|$)/i.test(shihabLower) ||
      /(?:thumbnail|poster|sprite)/i.test(shihabLower)
    ) {
      return false;
    }
    if (
      mehediCt.startsWith("video/") ||
      mehediCt.startsWith("audio/") ||
      mehediCt.includes("mpegurl") ||
      mehediCt.includes("dash+xml")
    ) {
      return true;
    }
    const shihabPathKey = shihabExtractUrlPathKey(mehediUrl);
    if (shihabPathKey && shihabSegmentPathToPlaylistUrl.has(shihabPathKey)) {
      return true;
    }
    // For Meta ?efg= URLs, require video/media host or media path marker so image_urlgen assets on scontent.* are never treated as video!
    const shihabHasMetaVideoEfg =
      shihabLower.includes("efg=") &&
      (shihabLower.includes("video.") ||
       shihabLower.includes("video-") ||
       shihabLower.includes("/v/t42") ||
       shihabLower.includes("/v/t50") ||
       shihabLower.includes("/v/t66") ||
       shihabLower.includes("bytestart=") ||
       /\.(mp4|m4a|m4v|webm)(\?|#|$)/i.test(shihabLower));
    return (
      shihabLower.includes("/videoplayback") ||
      /\.(mp4|webm|mkv|m4a|m4v|mov|flv|m3u8|m3u|mpd)(\?|#|$)/i.test(shihabLower) ||
      shihabHasMetaVideoEfg ||
      shihabLower.includes("mime=video") ||
      shihabLower.includes("mime=audio") ||
      shihabLower.includes("mime_type=video") ||
      shihabLower.includes("mime_type=audio") ||
      shihabLower.includes("dms.licdn.com/playlist/vid") ||
      shihabLower.includes("video.twimg.com/")
    );
  }

  function mehediResolvePlaylistParentForSegment(shihabRawUrl) {
    if (!shihabRawUrl) return "";
    const mehediPathKey = shihabExtractUrlPathKey(shihabRawUrl);
    if (mehediPathKey && shihabSegmentPathToPlaylistUrl.has(mehediPathKey)) {
      return shihabSegmentPathToPlaylistUrl.get(mehediPathKey) || "";
    }
    const shihabClean = mehediNormalizeHookMediaUrl(shihabRawUrl);
    const mehediVarInfo = shihabVariantUrlToMasterInfo.get(shihabClean) || shihabVariantUrlToMasterInfo.get(mehediPathKey);
    if (mehediVarInfo && mehediVarInfo.masterUrl) {
      return mehediVarInfo.masterUrl;
    }
    return "";
  }

  function mehediRememberFetchedSlice(shihabRawUrl, mehediContentType) {
    const shihabClean = mehediNormalizeHookMediaUrl(shihabRawUrl);
    if (!shihabClean || !shihabLooksLikeMediaSliceUrl(shihabClean, mehediContentType)) return;
    const mehediCt = String(mehediContentType || "").toLowerCase();
    // Map HLS/DASH segments & child playlists back to their downloadable parent playlist URL so blob: bindings match cleanly!
    const shihabParentPlaylist = mehediResolvePlaylistParentForSegment(shihabClean);
    const mehediEffectiveBindUrl = shihabParentPlaylist || shihabClean;
    // Never bind raw unmapped .ts/.m4s segments directly if we don't know their parent playlist
    if (!shihabParentPlaylist && (/\.(ts|m4s|cmfv|cmfa)(\?|#|$)/i.test(mehediEffectiveBindUrl) || mehediCt.includes("mp2t"))) {
      return;
    }
    let shihabTrackType = "";
    if (!shihabParentPlaylist && (mehediCt.startsWith("audio/") || shihabClean.includes("mime=audio") || shihabClean.includes("mime_type=audio"))) {
      shihabTrackType = "audio";
    } else if (!shihabParentPlaylist && (mehediCt.startsWith("video/") || shihabClean.includes("mime=video") || shihabClean.includes("mime_type=video"))) {
      shihabTrackType = "video";
    }
    shihabRecentFetchedSlices.unshift({
      shihabUrl: mehediEffectiveBindUrl,
      mehediTrackType: shihabTrackType,
      shihabAtMs: Date.now()
    });
    if (shihabRecentFetchedSlices.length > 80) {
      shihabRecentFetchedSlices.pop();
    }
  }

  function shihabDecodeXmlEntities(mehediStr) {
    return String(mehediStr || "")
      .replace(/&amp;/g, "&")
      .replace(/&lt;/g, "<")
      .replace(/&gt;/g, ">")
      .replace(/&quot;/g, '"')
      .replace(/&#39;/g, "'")
      .replace(/&#x2F;/gi, "/")
      .replace(/&#x3D;/gi, "=");
  }

  function mehediHeightToStandardLabel(shihabWidth, mehediHeight) {
    const shihabW = Number(shihabWidth || 0);
    const mehediH = Number(mehediHeight || 0);
    if (shihabW <= 0 && mehediH <= 0) return "";
    const shihabShortEdge = shihabW > 0 && mehediH > 0 ? Math.min(shihabW, mehediH) : Math.max(shihabW, mehediH);
    if (shihabShortEdge >= 2000) return "2160p";
    if (shihabShortEdge >= 1350) return "1440p";
    if (shihabShortEdge >= 1000) return "1080p";
    if (shihabShortEdge >= 680) return "720p";
    if (shihabShortEdge >= 510) return "540p";
    if (shihabShortEdge >= 440) return "480p";
    if (shihabShortEdge >= 320) return "360p";
    if (shihabShortEdge >= 210) return "240p";
    return "144p";
  }

  // Parse DASH MPD XML — efg asset ID inside the MPD ALWAYS takes priority over any external JSON hint!
  function shihabParseDashMpdXml(mehediXmlText, shihabDirectVideoIdHint, mehediTitleHint, shihabShortcodeHint, mehediBaseUrlHint, shihabExtraAltIds) {
    if (!mehediXmlText || typeof mehediXmlText !== "string" || !mehediXmlText.includes("<MPD")) {
      return "";
    }
    if (/<ContentProtection\b|cenc:pssh/i.test(mehediXmlText)) {
      return "";
    }

    try {
      const shihabParser = new DOMParser();
      const mehediDoc = shihabParser.parseFromString(mehediXmlText, "application/xml");
      const shihabMpdEl = mehediDoc.querySelector("MPD");
      if (!shihabMpdEl) return "";

      let mehediDurationSec = 0;
      const shihabDurAttr = shihabMpdEl.getAttribute("mediaPresentationDuration") || "";
      const mehediDurMatch = shihabDurAttr.match(/PT(?:(\d+)H)?(?:(\d+)M)?(?:([\d.]+)S)?/i);
      if (mehediDurMatch) {
        mehediDurationSec =
          (parseFloat(mehediDurMatch[1] || "0") * 3600) +
          (parseFloat(mehediDurMatch[2] || "0") * 60) +
          parseFloat(mehediDurMatch[3] || "0");
      }

      const shihabReps = Array.from(mehediDoc.querySelectorAll("Representation"));
      const mehediDiscoveredList = [];
      let mehediVideoEfgGroup = "";
      let shihabAudioEfgGroup = "";
      const mehediSharedAltSet = new Set(Array.isArray(shihabExtraAltIds) ? shihabExtraAltIds.filter(Boolean).map(String) : []);
      if (shihabDirectVideoIdHint) {
        mehediSharedAltSet.add(String(shihabDirectVideoIdHint));
        mehediSharedAltSet.add(`vid:${shihabDirectVideoIdHint}`);
      }
      if (shihabShortcodeHint) {
        mehediSharedAltSet.add(String(shihabShortcodeHint));
      }

      for (const mehediRep of shihabReps) {
        const shihabParentAdapt = mehediRep.parentElement;
        if (mehediRep.querySelector("ContentProtection") || (shihabParentAdapt && shihabParentAdapt.querySelector("ContentProtection"))) {
          continue;
        }
        const mehediBaseEl = mehediRep.querySelector("BaseURL");
        if (!mehediBaseEl || !mehediBaseEl.textContent) continue;

        let mehediInheritedBase = mehediBaseUrlHint || location.href;
        try {
          const shihabMpdBase = shihabMpdEl.querySelector(":scope > BaseURL");
          if (shihabMpdBase && shihabMpdBase.textContent) {
            mehediInheritedBase = new URL(shihabDecodeXmlEntities(shihabMpdBase.textContent.trim()), mehediInheritedBase).toString();
          }
          const shihabPeriodEl = shihabParentAdapt ? shihabParentAdapt.parentElement : null;
          const mehediPeriodBase = shihabPeriodEl ? shihabPeriodEl.querySelector(":scope > BaseURL") : null;
          if (mehediPeriodBase && mehediPeriodBase.textContent) {
            mehediInheritedBase = new URL(shihabDecodeXmlEntities(mehediPeriodBase.textContent.trim()), mehediInheritedBase).toString();
          }
          const shihabAdaptBase = shihabParentAdapt ? shihabParentAdapt.querySelector(":scope > BaseURL") : null;
          if (shihabAdaptBase && shihabAdaptBase.textContent) {
            mehediInheritedBase = new URL(shihabDecodeXmlEntities(shihabAdaptBase.textContent.trim()), mehediInheritedBase).toString();
          }
        } catch (_) {}

        const shihabRawBase = shihabDecodeXmlEntities(mehediBaseEl.textContent.trim());
        let mehediResolvedUrl = "";
        try {
          mehediResolvedUrl = new URL(shihabRawBase, mehediInheritedBase).toString();
        } catch (_) {
          continue;
        }
        const shihabCleanUrl = mehediNormalizeHookMediaUrl(mehediResolvedUrl);
        if (!shihabCleanUrl) continue;

        const mehediMime = (
          mehediRep.getAttribute("mimeType") ||
          (shihabParentAdapt && shihabParentAdapt.getAttribute("mimeType")) ||
          ""
        ).toLowerCase();
        const shihabCodecs = (
          mehediRep.getAttribute("codecs") ||
          (shihabParentAdapt && shihabParentAdapt.getAttribute("codecs")) ||
          ""
        ).toLowerCase();
        const mehediContentTypeAttr = (
          (shihabParentAdapt && shihabParentAdapt.getAttribute("contentType")) ||
          ""
        ).toLowerCase();

        const shihabWidth = parseInt(mehediRep.getAttribute("width") || "0", 10) || 0;
        const mehediHeight = parseInt(mehediRep.getAttribute("height") || "0", 10) || 0;
        const shihabBandwidth = parseInt(mehediRep.getAttribute("bandwidth") || "0", 10) || 0;
        const mehediQualityLabelAttr = mehediRep.getAttribute("FBQualityLabel") || mehediRep.getAttribute("quality_label") || "";

        const shihabIsAudio =
          mehediMime.startsWith("audio/") ||
          mehediContentTypeAttr === "audio" ||
          (shihabWidth === 0 && mehediHeight === 0 && (shihabCodecs.startsWith("mp4a") || shihabCodecs.includes("opus") || shihabCodecs.includes("aac")));

        let mehediEstBytes = -1;
        const shihabClenParam = (() => {
          try { return parseInt(new URL(shihabCleanUrl).searchParams.get("clen") || "-1", 10); } catch (_) { return -1; }
        })();
        if (shihabClenParam > 0) {
          mehediEstBytes = shihabClenParam;
        } else if (shihabBandwidth > 0 && mehediDurationSec > 0.5) {
          mehediEstBytes = Math.round((shihabBandwidth * mehediDurationSec) / 8);
        }

        const shihabEfgInfo = mehediExtractEfgIds(shihabCleanUrl);
        for (const mehediAlt of shihabEfgInfo.shihabAltIds) {
          mehediSharedAltSet.add(mehediAlt);
        }
        if (shihabEfgInfo.mehediCanonicalGroup) {
          if (!shihabIsAudio && !mehediVideoEfgGroup) {
            mehediVideoEfgGroup = shihabEfgInfo.mehediCanonicalGroup;
          } else if (shihabIsAudio && !shihabAudioEfgGroup) {
            shihabAudioEfgGroup = shihabEfgInfo.mehediCanonicalGroup;
          }
        }

        const mehediResLabel = shihabIsAudio
          ? ""
          : (mehediQualityLabelAttr.match(/\d{3,4}p/i)
              ? mehediQualityLabelAttr.match(/\d{3,4}p/i)[0].toLowerCase()
              : mehediHeightToStandardLabel(shihabWidth, mehediHeight));

        mehediDiscoveredList.push({
          shihabUrl: shihabCleanUrl,
          mehediMimeType: mehediMime || (shihabIsAudio ? "audio/mp4" : "video/mp4"),
          shihabCodecs: shihabCodecs,
          mehediTrackRole: shihabIsAudio ? "audio" : "video_only",
          shihabWidth: shihabWidth,
          mehediHeight: mehediHeight,
          shihabResolution: mehediResLabel,
          mehediBandwidth: shihabBandwidth,
          shihabSizeBytes: mehediEstBytes,
          mehediDurationSec: mehediDurationSec > 0 ? mehediDurationSec : 0,
          shihabGroupKey: "",
          mehediShortcode: shihabShortcodeHint || "",
          mehediAltIds: [],
          shihabTitleHint: mehediTitleHint || ""
        });
      }

      if (mehediDiscoveredList.length > 0) {
        const shihabFirstPathname = (() => {
          try { return new URL(mehediDiscoveredList[0].shihabUrl).pathname; } catch (_) { return mehediDiscoveredList[0].shihabUrl.slice(0, 80); }
        })();

        // Authoritative MPD group key: efg asset ID from video BaseURL ALWAYS wins over any JSON hint!
        const shihabFinalGroup =
          mehediVideoEfgGroup ||
          shihabAudioEfgGroup ||
          (shihabDirectVideoIdHint ? `vid:${shihabDirectVideoIdHint}` : "") ||
          (shihabShortcodeHint ? `sc:${shihabShortcodeHint}` : "") ||
          `mpd:${shihabFnv1aStringHash(shihabFirstPathname)}`;

        mehediSharedAltSet.add(shihabFinalGroup);
        const mehediFinalAltList = Array.from(mehediSharedAltSet);

        for (const shihabDiscItem of mehediDiscoveredList) {
          shihabDiscItem.shihabGroupKey = shihabFinalGroup;
          shihabDiscItem.mehediAltIds = mehediFinalAltList;
          if (shihabDiscItem.shihabUrl) {
            mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabDiscItem.shihabUrl, shihabFinalGroup, 400);
            mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabExtractUrlPathKey(shihabDiscItem.shihabUrl), shihabFinalGroup, 400);
          }
        }

        const shihabSig = `${shihabFinalGroup}:${mehediDiscoveredList.length}:${mehediTitleHint ? 1 : 0}`;
        if (!mehediEmittedManifestKeys.has(shihabSig)) {
          shihabMarkEmittedManifestKey(shihabSig);
          shihabPostToContentBridge("mehedi_manifest_streams", {
            shihabStreams: mehediDiscoveredList,
            mehediGroupKey: shihabFinalGroup,
            shihabShortcode: shihabShortcodeHint || "",
            mehediAltIds: mehediFinalAltList,
            mehediTitleHint: mehediTitleHint || ""
          });
        }
        return shihabFinalGroup;
      }
    } catch (_) {}
    return "";
  }

  // Parse HLS (#EXTM3U) master & media playlists directly from the page's own fetch/XHR responses
  // (0 extra requests, 0 403/CORS issues on hotlink-protected streaming embeds, exact segment->playlist MSE correlation!)
  function mehediParseHlsPlaylistText(shihabHlsText, mehediSourceUrl) {
    shihabResetHookNavigationCachesIfChanged();
    if (!shihabHlsText || typeof shihabHlsText !== "string") return "";
    const shihabTrim = shihabHlsText.trimStart();
    if (!shihabTrim.startsWith("#EXTM3U")) return "";
    const shihabCleanSource = mehediNormalizeHookMediaUrl(mehediSourceUrl || "");
    if (!shihabCleanSource) return "";

    // Respect DRM / encrypted HLS streams (never bypass #EXT-X-KEY or #EXT-X-SESSION-KEY unless METHOD=NONE)
    if (shihabIsHlsManifestEncryptedHook(shihabTrim)) {
      return "";
    }

    const mehediLines = shihabTrim.split(/\r?\n/).map((shihabL) => shihabL.trim()).filter(Boolean);
    const shihabSourcePathKey = shihabExtractUrlPathKey(shihabCleanSource);
    const shihabCanonicalHlsKey = shihabCanonicalHlsGroupKeyUrl(shihabCleanSource);
    const mehediReferer = shihabGetSafeHttpReferer();
    const shihabOrigin = shihabGetSafeHttpOrigin();

    // A) Master Playlist (#EXT-X-STREAM-INF)
    if (shihabTrim.includes("#EXT-X-STREAM-INF")) {
      const shihabAudioGroups = new Map();
      for (let mehediI = 0; mehediI < mehediLines.length; mehediI++) {
        const shihabLine = mehediLines[mehediI];
        if (shihabLine.startsWith("#EXT-X-MEDIA:") && /TYPE=AUDIO/i.test(shihabLine)) {
          const shihabGrp = (shihabLine.match(/GROUP-ID="([^"]+)"/i) || [])[1];
          const mehediUri = (shihabLine.match(/URI="([^"]+)"/i) || [])[1];
          if (shihabGrp && mehediUri) {
            try {
              const shihabAbsAud = new URL(mehediUri, shihabCleanSource).toString();
              if (!shihabAudioGroups.has(shihabGrp) || /DEFAULT=YES/i.test(shihabLine)) {
                shihabAudioGroups.set(shihabGrp, shihabAbsAud);
              }
            } catch (_) {}
          }
        }
      }

      const shihabMappedGroup =
        shihabMediaUrlToGroupKey.get(shihabCleanSource) ||
        shihabMediaUrlToGroupKey.get(shihabCanonicalHlsKey) ||
        shihabMediaUrlToGroupKey.get(shihabSourcePathKey) ||
        "";
      const shihabLiHlsM = !shihabMappedGroup ? shihabCleanSource.match(/licdn\.com\/playlist\/vid\/(?:v\d+\/)?([A-Za-z0-9_-]{6,})\//i) : null;
      const shihabTwHlsM = (!shihabMappedGroup && !shihabLiHlsM) ? shihabCleanSource.match(/twimg\.com\/(?:ext_tw_video|amplify_video|tweet_video)\/([A-Za-z0-9_-]+)\//i) : null;
      const mehediHlsGroupKey =
        shihabMappedGroup ||
        (shihabLiHlsM ? `li:${shihabLiHlsM[1]}` : "") ||
        (shihabTwHlsM ? `twv:${shihabTwHlsM[1]}` : "") ||
        `hls:${shihabFnv1aStringHash(shihabCanonicalHlsKey || shihabSourcePathKey)}`;
      const shihabAltSet = new Set([mehediHlsGroupKey, shihabCleanSource, shihabCanonicalHlsKey]);
      if (shihabLiHlsM) shihabAltSet.add(shihabLiHlsM[1]);
      if (shihabTwHlsM) shihabAltSet.add(shihabTwHlsM[1]);

      const mehediVariants = [];
      for (let shihabI = 0; shihabI < mehediLines.length; shihabI++) {
        const mehediInf = mehediLines[shihabI];
        if (!mehediInf.startsWith("#EXT-X-STREAM-INF")) continue;

        // Advance past any intervening # tag/comment lines to locate the actual variant URI line (stop on next STREAM-INF)
        let shihabUriIdx = shihabI + 1;
        let mehediHitNextInf = false;
        while (shihabUriIdx < mehediLines.length && mehediLines[shihabUriIdx].startsWith("#")) {
          if (mehediLines[shihabUriIdx].startsWith("#EXT-X-STREAM-INF")) {
            mehediHitNextInf = true;
            break;
          }
          shihabUriIdx++;
        }
        if (mehediHitNextInf) {
          shihabI = shihabUriIdx - 1;
          continue;
        }
        if (shihabUriIdx >= mehediLines.length) break;
        const shihabRawVarUri = mehediLines[shihabUriIdx];
        shihabI = shihabUriIdx;

        let mehediVariantUrl = "";
        try {
          mehediVariantUrl = mehediNormalizeHookMediaUrl(new URL(shihabRawVarUri, shihabCleanSource).toString());
        } catch (_) {
          continue;
        }
        if (!mehediVariantUrl) continue;

        const shihabResAttr = mehediInf.match(/RESOLUTION=(\d+)x(\d+)/i);
        const mehediW = shihabResAttr ? parseInt(shihabResAttr[1], 10) : 0;
        const shihabH = shihabResAttr ? parseInt(shihabResAttr[2], 10) : 0;
        const mehediBwMatch = mehediInf.match(/BANDWIDTH=(\d+)/i);
        const shihabBw = mehediBwMatch ? parseInt(mehediBwMatch[1], 10) : 0;
        const mehediAudGrp = (mehediInf.match(/AUDIO="([^"]+)"/i) || [])[1] || "";
        const shihabPairedAudUrl = mehediAudGrp ? (shihabAudioGroups.get(mehediAudGrp) || "") : "";

        const mehediVarInfo = { masterUrl: shihabCleanSource, groupKey: mehediHlsGroupKey };
        mehediSetBoundedMap(shihabVariantUrlToMasterInfo, mehediVariantUrl, mehediVarInfo, 300);
        mehediSetBoundedMap(shihabVariantUrlToMasterInfo, shihabCanonicalHlsGroupKeyUrl(mehediVariantUrl), mehediVarInfo, 300);
        if (shihabPairedAudUrl) {
          mehediSetBoundedMap(shihabVariantUrlToMasterInfo, shihabPairedAudUrl, mehediVarInfo, 300);
          mehediSetBoundedMap(shihabVariantUrlToMasterInfo, shihabCanonicalHlsGroupKeyUrl(shihabPairedAudUrl), mehediVarInfo, 300);
        }

        mehediVariants.push({
          shihabUrl: mehediVariantUrl,
          mehediMimeType: "application/vnd.apple.mpegurl",
          shihabExt: "m3u8",
          shihabCodecs: "",
          mehediTrackRole: shihabPairedAudUrl ? "video_only" : "progressive",
          shihabWidth: mehediW,
          mehediHeight: shihabH,
          shihabResolution: mehediHeightToStandardLabel(mehediW, shihabH),
          mehediBandwidth: shihabBw,
          shihabSizeBytes: -1,
          mehediDurationSec: 0,
          shihabGroupKey: mehediHlsGroupKey,
          mehediShortcode: "",
          mehediAltIds: Array.from(shihabAltSet),
          mehediAudioCompanionUrl: shihabPairedAudUrl,
          mehediParentMasterUrl: shihabCleanSource,
          mehediCapturedReferer: mehediReferer,
          shihabOrigin: shihabOrigin,
          shihabSkipBinaryProbe: true,
          shihabTitleHint: ""
        });
      }

      if (mehediVariants.length > 0) {
        mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabCleanSource, mehediHlsGroupKey, 240);
        mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabCanonicalHlsKey, mehediHlsGroupKey, 240);
        mehediRememberFetchedSlice(shihabCleanSource, "application/vnd.apple.mpegurl");

        const shihabSig = `hls_m:${mehediHlsGroupKey}:${mehediVariants.length}`;
        if (!mehediEmittedManifestKeys.has(shihabSig)) {
          shihabMarkEmittedManifestKey(shihabSig);
          shihabPostToContentBridge("mehedi_manifest_streams", {
            shihabStreams: mehediVariants,
            mehediGroupKey: mehediHlsGroupKey,
            shihabShortcode: "",
            mehediAltIds: Array.from(shihabAltSet),
            mehediTitleHint: ""
          });
        }
        return mehediHlsGroupKey;
      }
      return "";
    }

    // B) Media Playlist (#EXTINF) — bind init/first segments to parent master (or self) for exact MSE correlation!
    if (shihabTrim.includes("#EXTINF:")) {
      const shihabParentInfo =
        shihabVariantUrlToMasterInfo.get(shihabCleanSource) ||
        shihabVariantUrlToMasterInfo.get(shihabCanonicalHlsKey) ||
        null;
      const mehediBindTargetUrl = (shihabParentInfo && shihabParentInfo.masterUrl) || shihabCleanSource;
      const shihabLiMediaM = shihabCleanSource.match(/licdn\.com\/playlist\/vid\/(?:v\d+\/)?([A-Za-z0-9_-]{6,})\//i);
      const shihabTwMediaM = !shihabLiMediaM ? shihabCleanSource.match(/twimg\.com\/(?:ext_tw_video|amplify_video|tweet_video)\/([A-Za-z0-9_-]+)\//i) : null;
      const shihabGroupKey =
        (shihabParentInfo && shihabParentInfo.groupKey) ||
        shihabMediaUrlToGroupKey.get(shihabCleanSource) ||
        shihabMediaUrlToGroupKey.get(shihabCanonicalHlsKey) ||
        (shihabLiMediaM ? `li:${shihabLiMediaM[1]}` : "") ||
        (shihabTwMediaM ? `twv:${shihabTwMediaM[1]}` : "") ||
        `hls:${shihabFnv1aStringHash(shihabCanonicalHlsKey || shihabSourcePathKey)}`;

      let mehediTotalDur = 0;
      let shihabMappedSegs = 0;
      for (let mehediI = 0; mehediI < mehediLines.length; mehediI++) {
        const shihabL = mehediLines[mehediI];
        if (shihabL.startsWith("#EXT-X-MAP:")) {
          const mehediMapUri = (shihabL.match(/URI="([^"]+)"/i) || [])[1];
          if (mehediMapUri) {
            try {
              const shihabAbsMap = new URL(mehediMapUri, shihabCleanSource).toString();
              mehediSetBoundedMap(shihabSegmentPathToPlaylistUrl, shihabExtractUrlPathKey(shihabAbsMap), mehediBindTargetUrl, 600);
            } catch (_) {}
          }
        } else if (shihabL.startsWith("#EXTINF:")) {
          const mehediDurM = shihabL.match(/^#EXTINF:\s*([\d.]+)/i);
          if (mehediDurM) {
            mehediTotalDur += parseFloat(mehediDurM[1]) || 0;
          }
          if (shihabMappedSegs < 5) {
            let shihabSegIdx = mehediI + 1;
            while (shihabSegIdx < mehediLines.length && mehediLines[shihabSegIdx].startsWith("#")) {
              shihabSegIdx++;
            }
            if (shihabSegIdx < mehediLines.length) {
              try {
                const shihabAbsSeg = new URL(mehediLines[shihabSegIdx], shihabCleanSource).toString();
                mehediSetBoundedMap(shihabSegmentPathToPlaylistUrl, shihabExtractUrlPathKey(shihabAbsSeg), mehediBindTargetUrl, 600);
                shihabMappedSegs++;
              } catch (_) {}
            }
          }
        }
      }

      mehediSetBoundedMap(shihabMediaUrlToGroupKey, mehediBindTargetUrl, shihabGroupKey, 240);
      mehediRememberFetchedSlice(mehediBindTargetUrl, "application/vnd.apple.mpegurl");

      // Emit standalone media playlist if not already covered by an expanded master playlist
      if (!shihabParentInfo) {
        const shihabPathDims = shihabCleanSource.match(/\/(\d{3,4})x(\d{3,4})\//);
        const mehediPathP = shihabCleanSource.match(/(?:^|[^0-9])(2160p|1440p|1080p|720p|640p|540p|480p|360p|240p|144p)(?:[^0-9]|$)/i);
        const shihabW = shihabPathDims ? parseInt(shihabPathDims[1], 10) : 0;
        const mehediH = shihabPathDims ? parseInt(shihabPathDims[2], 10) : 0;
        const shihabRes = mehediPathP ? mehediPathP[1].toLowerCase() : mehediHeightToStandardLabel(shihabW, mehediH);
        const mehediStandaloneAltSet = new Set([shihabGroupKey, shihabCleanSource, shihabCanonicalHlsKey]);
        if (shihabLiMediaM) mehediStandaloneAltSet.add(shihabLiMediaM[1]);
        if (shihabTwMediaM) mehediStandaloneAltSet.add(shihabTwMediaM[1]);
        const shihabStandaloneAlts = Array.from(mehediStandaloneAltSet);
        const shihabSig = `hls_s:${shihabGroupKey}:${shihabRes}`;
        if (!mehediEmittedManifestKeys.has(shihabSig)) {
          shihabMarkEmittedManifestKey(shihabSig);
          shihabPostToContentBridge("mehedi_manifest_streams", {
            shihabStreams: [{
              shihabUrl: shihabCleanSource,
              mehediMimeType: "application/vnd.apple.mpegurl",
              shihabExt: "m3u8",
              shihabCodecs: "",
              mehediTrackRole: "progressive",
              shihabWidth: shihabW,
              mehediHeight: mehediH,
              shihabResolution: shihabRes,
              mehediBandwidth: 0,
              shihabSizeBytes: -1,
              mehediDurationSec: mehediTotalDur > 0 ? Math.round(mehediTotalDur) : 0,
              shihabGroupKey: shihabGroupKey,
              mehediShortcode: "",
              mehediAltIds: shihabStandaloneAlts,
              mehediCapturedReferer: mehediReferer,
              shihabOrigin: shihabOrigin,
              shihabSkipBinaryProbe: true,
              shihabTitleHint: ""
            }],
            mehediGroupKey: shihabGroupKey,
            shihabShortcode: "",
            mehediAltIds: shihabStandaloneAlts,
            mehediTitleHint: ""
          });
        }
      }
      return shihabGroupKey;
    }
    return "";
  }

  // Extract YouTube plain unencrypted streamingData formats & notify desktop InnerTube resolver
  function mehediInspectYouTubePlayerResponse(shihabPlayerObj, mehediCustomUserAgent) {
    if (!shihabPlayerObj || typeof shihabPlayerObj !== "object") return "";
    const mehediStreaming = shihabPlayerObj.streamingData;
    const shihabDetails = shihabPlayerObj.videoDetails || {};

    const mehediVideoId = String(shihabDetails.videoId || "");
    const shihabVideoTitle = String(shihabDetails.title || "");
    const mehediAuthor = String(shihabDetails.author || "");
    const shihabDurationSec = Number(shihabDetails.lengthSeconds || 0);
    const shihabTitleHint = shihabVideoTitle || (mehediAuthor ? `${mehediAuthor} - YouTube Video` : "");
    const mehediYtGroupKey = mehediVideoId ? `yt:${mehediVideoId}` : "";

    if (mehediVideoId && /^[A-Za-z0-9_-]{11}$/.test(mehediVideoId) && !mehediCustomUserAgent) {
      const shihabDiscSig = `ytdisc:${mehediVideoId}:${shihabTitleHint ? 1 : 0}`;
      if (!mehediEmittedManifestKeys.has(shihabDiscSig)) {
        shihabMarkEmittedManifestKey(shihabDiscSig);
        let mehediVisData = "";
        try {
          mehediVisData = String(
            (shihabPlayerObj.responseContext && shihabPlayerObj.responseContext.visitorData) ||
            (window.ytcfg && typeof window.ytcfg.get === "function" && window.ytcfg.get("VISITOR_DATA")) ||
            ""
          );
          if (mehediVisData.includes("%")) {
            mehediVisData = decodeURIComponent(mehediVisData);
          }
        } catch (_) {}
        shihabPostToContentBridge("shihab_youtube_video_discovered", {
          shihabVideoId: mehediVideoId,
          mehediTitleHint: shihabTitleHint,
          shihabDurationSec: shihabDurationSec,
          mehediVisitorData: mehediVisData
        });
      }
    }

    if (!mehediStreaming || typeof mehediStreaming !== "object") return mehediYtGroupKey;

    const shihabAllRawFormats = [
      ...(Array.isArray(mehediStreaming.formats) ? mehediStreaming.formats : []),
      ...(Array.isArray(mehediStreaming.adaptiveFormats) ? mehediStreaming.adaptiveFormats : [])
    ];
    const mehediHasDefaultAudioFlag = shihabAllRawFormats.some(
      (shihabF) => shihabF && shihabF.audioTrack && shihabF.audioTrack.audioIsDefault === true
    );

    const mehediOut = [];
    const shihabFormatBuckets = [
      { mehediList: mehediStreaming.formats, shihabDefaultRole: "progressive" },
      { mehediList: mehediStreaming.adaptiveFormats, shihabDefaultRole: "adaptive" }
    ];

    for (const shihabBucket of shihabFormatBuckets) {
      if (!Array.isArray(shihabBucket.mehediList)) continue;
      for (const mehediFmt of shihabBucket.mehediList) {
        if (!mehediFmt || typeof mehediFmt.url !== "string" || !mehediFmt.url.startsWith("http")) {
          continue;
        }
        if (mehediFmt.drmFamilies || mehediFmt.type === "FORMAT_STREAM_TYPE_OTF") {
          continue;
        }
        if (mehediHasDefaultAudioFlag && mehediFmt.audioTrack && mehediFmt.audioTrack.audioIsDefault !== true) {
          continue;
        }
        const shihabCleanUrl = mehediNormalizeHookMediaUrl(mehediFmt.url);
        if (!shihabCleanUrl || shihabIsPoisonedYouTubeWebUrl(shihabCleanUrl)) continue;

        const mehediMimeRaw = String(mehediFmt.mimeType || "").toLowerCase();
        const shihabMimeBase = mehediMimeRaw.split(";")[0].trim();
        if (shihabMimeBase.includes("3gpp")) continue;
        const mehediIsAudio = shihabMimeBase.startsWith("audio/");
        const shihabRole = shihabBucket.shihabDefaultRole === "progressive"
          ? "progressive"
          : (mehediIsAudio ? "audio" : "video_only");

        const mehediW = Number(mehediFmt.width || 0);
        const shihabH = Number(mehediFmt.height || 0);
        let mehediRes = "";
        if (!mehediIsAudio) {
          const shihabQMatch = String(mehediFmt.qualityLabel || "").match(/(\d{3,4}p)/i);
          mehediRes = shihabQMatch ? shihabQMatch[1].toLowerCase() : mehediHeightToStandardLabel(mehediW, shihabH);
        }

        const mehediFmtDurSec = mehediFmt.approxDurationMs ? (Number(mehediFmt.approxDurationMs) / 1000) : shihabDurationSec;
        let shihabBytes = parseInt(String(mehediFmt.contentLength || "-1"), 10);
        if (!(shihabBytes > 0) && mehediFmt.bitrate && mehediFmtDurSec > 0) {
          shihabBytes = Math.round((Number(mehediFmt.bitrate) * mehediFmtDurSec) / 8);
        }
        const mehediIsOrigAud = Boolean(
          (mehediFmt.audioTrack && mehediFmt.audioTrack.audioIsDefault === true) ||
          (mehediFmt.audioTrack && /original/i.test(String(mehediFmt.audioTrack.displayName || ""))) ||
          (mehediIsAudio && !mehediHasDefaultAudioFlag)
        );
        const shihabIsHdr = Boolean(
          /HDR/i.test(String(mehediFmt.qualityLabel || "")) ||
          (mehediFmt.colorInfo && /SMPTEST2084|ARIB_STD_B67/i.test(String(mehediFmt.colorInfo.transferCharacteristics || "")))
        );

        mehediOut.push({
          shihabUrl: shihabCleanUrl,
          mehediMimeType: shihabMimeBase || (mehediIsAudio ? "audio/webm" : "video/mp4"),
          shihabCodecs: mehediMimeRaw,
          mehediTrackRole: shihabRole,
          shihabWidth: mehediW,
          mehediHeight: shihabH,
          shihabResolution: mehediRes,
          mehediBandwidth: Number(mehediFmt.bitrate || 0),
          shihabSizeBytes: shihabBytes > 0 ? shihabBytes : -1,
          mehediDurationSec: mehediFmtDurSec > 0 ? mehediFmtDurSec : 0,
          shihabGroupKey: mehediYtGroupKey,
          mehediShortcode: mehediVideoId,
          mehediAltIds: mehediVideoId ? [mehediVideoId, mehediYtGroupKey] : [],
          shihabTitleHint: shihabTitleHint,
          mehediCustomUserAgent: mehediCustomUserAgent || "",
          shihabIsOriginalAudio: mehediIsOrigAud,
          mehediIsHdr: shihabIsHdr
        });
      }
    }

    if (mehediOut.length > 0) {
      shihabPostToContentBridge("mehedi_manifest_streams", {
        shihabStreams: mehediOut,
        mehediGroupKey: mehediYtGroupKey,
        shihabShortcode: mehediVideoId,
        mehediAltIds: mehediVideoId ? [mehediVideoId, mehediYtGroupKey] : [],
        mehediTitleHint: shihabTitleHint
      });
    }
    return mehediYtGroupKey;
  }

  async function shihabResolveYouTubeInPageMainWorld(mehediVideoId, shihabVisitorData) {
    if (!mehediTopOrigFetch || !mehediVideoId || !/^[A-Za-z0-9_-]{11}$/.test(mehediVideoId)) return;
    if (!/youtube\.com$/i.test(location.hostname)) return;

    let mehediCleanVis = String(
      shihabVisitorData ||
      (window.ytcfg && typeof window.ytcfg.get === "function" && window.ytcfg.get("VISITOR_DATA")) ||
      ""
    );
    try {
      if (mehediCleanVis.includes("%")) {
        mehediCleanVis = decodeURIComponent(mehediCleanVis);
      }
    } catch (_) {}

    const mehediClients = [
      {
        shihabHeaderId: "101",
        mehediClientVer: "1.02",
        shihabUa: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
        mehediClientCtx: {
          clientName: "VISIONOS",
          clientVersion: "1.02",
          deviceMake: "Apple",
          deviceModel: "RealityDevice17,1",
          osName: "visionOS",
          osVersion: "26.5.23O471",
          hl: "en",
          utcOffsetMinutes: 0
        }
      },
      {
        shihabHeaderId: "3",
        mehediClientVer: "20.10.38",
        shihabUa: "com.google.android.youtube/20.10.38 (Linux; U; Android 14) gzip",
        mehediClientCtx: {
          clientName: "ANDROID",
          clientVersion: "20.10.38",
          androidSdkVersion: 34,
          osName: "Android",
          osVersion: "14",
          hl: "en",
          utcOffsetMinutes: 0
        }
      },
      {
        shihabHeaderId: "5",
        mehediClientVer: "20.10.4",
        shihabUa: "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
        mehediClientCtx: {
          clientName: "IOS",
          clientVersion: "20.10.4",
          deviceMake: "Apple",
          deviceModel: "iPhone16,2",
          osName: "iPhone",
          osVersion: "18.3.2.22D82",
          hl: "en",
          utcOffsetMinutes: 0
        }
      }
    ];

    for (const shihabCfg of mehediClients) {
      try {
        const mehediClientPayload = Object.assign({}, shihabCfg.mehediClientCtx);
        if (mehediCleanVis) {
          mehediClientPayload.visitorData = mehediCleanVis;
        }
        const shihabHeadersObj = {
          "Content-Type": "application/json",
          "X-YouTube-Client-Name": shihabCfg.shihabHeaderId,
          "X-YouTube-Client-Version": shihabCfg.mehediClientVer,
          "X-Goog-Api-Format-Version": "2"
        };
        if (mehediCleanVis) {
          shihabHeadersObj["X-Goog-Visitor-Id"] = mehediCleanVis;
        }
        const shihabResp = await mehediTopOrigFetch("/youtubei/v1/player?prettyPrint=false", {
          method: "POST",
          credentials: "omit",
          headers: shihabHeadersObj,
          body: JSON.stringify({
            videoId: mehediVideoId,
            racyCheckOk: true,
            contentCheckOk: true,
            context: { client: mehediClientPayload },
            playbackContext: { contentPlaybackContext: { html5Preference: "HTML5_PREF_WANTS" } }
          })
        });
        if (!shihabResp || !shihabResp.ok) continue;
        const mehediData = await shihabResp.json();
        if (
          mehediData &&
          mehediData.playabilityStatus &&
          mehediData.playabilityStatus.status === "OK" &&
          mehediData.streamingData
        ) {
          mehediInspectYouTubePlayerResponse(mehediData, shihabCfg.shihabUa);
          return;
        }
      } catch (_) {}
    }
  }

  function mehediStripHookTranslationSuffix(shihabRawText) {
    if (!shihabRawText) return "";
    return String(shihabRawText)
      .replace(/\s*(?:Hide translation|See translation|See original|Translated from [A-Za-z ]+)\s*$/gi, "")
      .replace(/\s+/g, " ")
      .trim();
  }

  function shihabIsGenuineVideoNode(mehediObj) {
    if (!mehediObj || typeof mehediObj !== "object") return false;
    const shihabTypeName = String(mehediObj.__typename || "");
    if (/^(?:Video|XDTGraphVideo|GraphVideo|Media|Clip)$/i.test(shihabTypeName)) return true;
    if (mehediObj.is_video === true || mehediObj.media_type === 2 || mehediObj.type === "video" || mehediObj.type === "animated_gif") return true;
    if (
      mehediObj.video_id ||
      mehediObj.video_fbid ||
      mehediObj.videoFBID ||
      mehediObj.video_dash_manifest ||
      mehediObj.dash_manifest ||
      mehediObj.dash_manifest_xml ||
      mehediObj.dash_manifest_xml_string ||
      mehediObj.dash_manifests ||
      mehediObj.videoDeliveryResponseFragment ||
      mehediObj.videoDeliveryResponseResult ||
      mehediObj.video_delivery_legacy_fields ||
      mehediObj.video_versions ||
      mehediObj.progressive_urls ||
      mehediObj.browser_native_hd_url ||
      mehediObj.browser_native_sd_url ||
      mehediObj.playable_url ||
      mehediObj.hd_src ||
      mehediObj.sd_src ||
      (mehediObj.video_info && Array.isArray(mehediObj.video_info.variants)) ||
      Array.isArray(mehediObj.progressiveStreams) ||
      Array.isArray(mehediObj.adaptiveStreams)
    ) {
      return true;
    }
    return false;
  }

  function shihabExtractTwVideoAssetIdFromUrl(mehediUrl) {
    if (!mehediUrl || typeof mehediUrl !== "string") return "";
    const shihabM = mehediUrl.match(/\/(?:ext_tw_video|ext_tw_video_thumb|amplify_video|amplify_video_thumb|tweet_video|tweet_video_thumb)\/([A-Za-z0-9_-]+)/i);
    return shihabM && shihabM[1] ? shihabM[1] : "";
  }

  // NEVER skip "require" or "__bbox"/"bbox" — Facebook/Instagram SSR <script type="application/json" data-sjs> wraps all feed data under {"require":[["ScheduledServerJS",...,[{"__bbox":{"require":[...]}}]]]}!
  const SHIHAB_JSON_SKIP_BLOAT_KEYS = new Set([
    "sr_payload", "hsrp", "hblp", "define", "prefetch_uris_v2", "segments",
    "encrypted_tracking", "tracking", "click_proof_validation_result", "debug_info",
    "feedback", "comments", "likers", "reactors", "top_reactions", "ufis",
    "comet_ufi_summary_and_actions_renderer", "story_ufi_container", "seen_by"
  ]);

  function shihabEmitFbPrefetchRepresentations(mehediRepList, shihabVideoIdHint, mehediTitleHint, shihabShortcodeHint, mehediExtraAlts, mehediDurationHint) {
    if (!Array.isArray(mehediRepList) || mehediRepList.length === 0) return "";
    const shihabFound = [];
    let mehediVidEfgGroup = "";
    let shihabAudEfgGroup = "";
    const mehediAltSet = new Set(Array.isArray(mehediExtraAlts) ? mehediExtraAlts.filter(Boolean).map(String) : []);
    if (shihabVideoIdHint && /^\d{5,}$/.test(String(shihabVideoIdHint))) {
      mehediAltSet.add(String(shihabVideoIdHint));
      mehediAltSet.add(`vid:${shihabVideoIdHint}`);
    }
    if (shihabShortcodeHint) mehediAltSet.add(String(shihabShortcodeHint));

    for (const mehediRep of mehediRepList) {
      if (!mehediRep || typeof mehediRep !== "object") continue;
      const shihabRawUrl = typeof mehediRep.base_url === "string"
        ? mehediRep.base_url
        : (typeof mehediRep.url === "string" ? mehediRep.url : "");
      if (!shihabRawUrl || !shihabRawUrl.startsWith("http")) continue;
      const shihabClean = mehediNormalizeHookMediaUrl(shihabRawUrl);
      if (!shihabClean || !shihabLooksLikeMediaSliceUrl(shihabClean, mehediRep.mime_type || "")) continue;

      const mehediMime = String(mehediRep.mime_type || mehediRep.mimeType || "").toLowerCase();
      const shihabCodecs = String(mehediRep.codecs || "").toLowerCase();
      const shihabW = Number(mehediRep.width || 0) || 0;
      const mehediH = Number(mehediRep.height || 0) || 0;
      const shihabBw = Number(mehediRep.bandwidth || 0) || 0;
      const shihabIsAud =
        mehediMime.startsWith("audio/") ||
        (shihabW === 0 && mehediH === 0 && (shihabCodecs.startsWith("mp4a") || shihabCodecs.includes("opus") || shihabCodecs.includes("aac")));

      const shihabEfgInfo = mehediExtractEfgIds(shihabClean);
      for (const mehediAlt of shihabEfgInfo.shihabAltIds) mehediAltSet.add(mehediAlt);
      if (shihabEfgInfo.mehediCanonicalGroup) {
        if (!shihabIsAud && !mehediVidEfgGroup) mehediVidEfgGroup = shihabEfgInfo.mehediCanonicalGroup;
        else if (shihabIsAud && !shihabAudEfgGroup) shihabAudEfgGroup = shihabEfgInfo.mehediCanonicalGroup;
      }

      const mehediQualAttr = String(mehediRep.quality_label || mehediRep.fb_quality_label || "");
      const shihabResLabel = shihabIsAud
        ? ""
        : (mehediQualAttr.match(/\d{3,4}p/i)
            ? mehediQualAttr.match(/\d{3,4}p/i)[0].toLowerCase()
            : mehediHeightToStandardLabel(shihabW, mehediH));

      shihabFound.push({
        shihabUrl: shihabClean,
        mehediMimeType: mehediMime || (shihabIsAud ? "audio/mp4" : "video/mp4"),
        shihabCodecs: shihabCodecs,
        mehediTrackRole: shihabIsAud ? "audio" : "video_only",
        shihabWidth: shihabW,
        mehediHeight: mehediH,
        shihabResolution: shihabResLabel,
        mehediBandwidth: shihabBw,
        shihabSizeBytes: -1,
        mehediDurationSec: mehediDurationHint > 0 ? mehediDurationHint : 0,
        shihabGroupKey: "",
        mehediShortcode: shihabShortcodeHint || String(shihabVideoIdHint || ""),
        mehediAltIds: [],
        shihabTitleHint: mehediTitleHint || ""
      });
    }

    if (shihabFound.length === 0) return "";
    const shihabFinalGroup =
      mehediVidEfgGroup ||
      shihabAudEfgGroup ||
      (shihabVideoIdHint ? `vid:${shihabVideoIdHint}` : "") ||
      (shihabShortcodeHint ? `sc:${shihabShortcodeHint}` : "") ||
      `fbp:${shihabFnv1aStringHash(shihabFound[0].shihabUrl.split("?")[0])}`;
    mehediAltSet.add(shihabFinalGroup);
    const mehediFinalAlts = Array.from(mehediAltSet);
    for (const shihabItem of shihabFound) {
      shihabItem.shihabGroupKey = shihabFinalGroup;
      shihabItem.mehediAltIds = mehediFinalAlts;
      mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabItem.shihabUrl, shihabFinalGroup, 400);
      mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabExtractUrlPathKey(shihabItem.shihabUrl), shihabFinalGroup, 400);
    }
    const shihabSig = `fbp:${shihabFinalGroup}:${shihabFound.length}:${mehediTitleHint ? 1 : 0}`;
    if (!mehediEmittedManifestKeys.has(shihabSig)) {
      shihabMarkEmittedManifestKey(shihabSig);
      shihabPostToContentBridge("mehedi_manifest_streams", {
        shihabStreams: shihabFound,
        mehediGroupKey: shihabFinalGroup,
        shihabShortcode: shihabShortcodeHint || String(shihabVideoIdHint || ""),
        mehediAltIds: mehediFinalAlts,
        mehediTitleHint: mehediTitleHint || ""
      });
    }
    return shihabFinalGroup;
  }

  // Walk JSON payloads without ever leaking Viewer/Page/User IDs or sibling Story captions across different videos!
  function shihabWalkJsonForMediaMetadata(mehediRootJson, shihabSharedBudget) {
    if (!mehediRootJson || typeof mehediRootJson !== "object") return;

    if (mehediRootJson.streamingData && mehediRootJson.videoDetails) {
      mehediInspectYouTubePlayerResponse(mehediRootJson);
    }

    const shihabBudget = shihabSharedBudget || { visited: 0, max: 80000 };
    const shihabStack = [{
      shihabNode: mehediRootJson,
      mehediParentCtx: {
        shihabStoryVideoId: "",
        shihabTweetRestId: "",
        mehediParentCode: "",
        shihabParentUser: "",
        mehediParentCaption: ""
      }
    }];
    let mehediLocalVisited = 0;

    while (shihabStack.length > 0 && shihabBudget.visited < shihabBudget.max) {
      const mehediFrame = shihabStack.pop();
      shihabBudget.visited++;
      mehediLocalVisited++;
      const shihabNode = mehediFrame && mehediFrame.shihabNode;
      let shihabInherited = mehediFrame ? mehediFrame.mehediParentCtx : {};
      if (!shihabNode || typeof shihabNode !== "object") continue;

      if (Array.isArray(shihabNode)) {
        for (let mehediI = shihabNode.length - 1; mehediI >= 0; mehediI--) {
          if (shihabNode[mehediI] && typeof shihabNode[mehediI] === "object") {
            shihabStack.push({
              shihabNode: shihabNode[mehediI],
              mehediParentCtx: shihabInherited
            });
          }
        }
        continue;
      }

      // Reset inherited story context ONLY at true outer FeedUnit / Story / Post / Tweet boundaries
      // (NEVER reset on inner StoryAttachment / CometFeedStoryVideoAttachment / Style / Renderer wrappers,
      // which sit between a Facebook Home Feed Story's caption/actors and its nested Video node!)
      const mehediTypeName = String(shihabNode.__typename || "");
      const shihabIsTweetBoundary =
        mehediTypeName === "Tweet" ||
        mehediTypeName === "TweetWithVisibilityResults" ||
        (typeof shihabNode.rest_id === "string" && /^\d{10,}$/.test(shihabNode.rest_id) && shihabNode.legacy && typeof shihabNode.legacy === "object");
      const mehediIsSubStoryWrapper = /Attachment|Style|Renderer|Section|Strategy|Wrapper|Context|Footer|Header|Overlay|Action|Indicator/i.test(mehediTypeName);
      const shihabIsOuterFeedStoryBoundary =
        !mehediIsSubStoryWrapper &&
        (mehediTypeName === "Story" ||
         mehediTypeName === "FBShortsStory" ||
         mehediTypeName === "Post" ||
         mehediTypeName === "Viewer" ||
         /FeedUnit$|NewsFeedEdge$|TimelineUnit$|Timeline$/i.test(mehediTypeName));

      if ((shihabIsOuterFeedStoryBoundary || shihabIsTweetBoundary) && mehediLocalVisited > 1) {
        shihabInherited = {
          shihabStoryVideoId: "",
          shihabTweetRestId: "",
          mehediParentCode: "",
          shihabParentUser: "",
          mehediParentCaption: ""
        };
      }

      const mehediLocalTweetId = (
        shihabIsTweetBoundary && shihabNode.rest_id && /^\d{8,}$/.test(String(shihabNode.rest_id))
          ? String(shihabNode.rest_id)
          : (shihabNode.conversation_id_str && shihabNode.id_str && typeof shihabNode.full_text === "string" && /^\d{8,}$/.test(String(shihabNode.id_str))
              ? String(shihabNode.id_str)
              : "")
      );
      const shihabTweetRestId = mehediLocalTweetId || shihabInherited.shihabTweetRestId || "";

      const mehediLocalCode = String(shihabNode.code || shihabNode.shortcode || "");
      const shihabExplicitVidField = shihabNode.video_id || shihabNode.video_fbid || shihabNode.videoFBID || shihabNode.videoFbid || "";
      const shihabDirectVideoId = shihabExplicitVidField
        ? String(shihabExplicitVidField)
        : (shihabIsGenuineVideoNode(shihabNode) && (shihabNode.pk || shihabNode.id || shihabNode.id_str)
            ? String(shihabNode.pk || shihabNode.id || shihabNode.id_str)
            : "");

      const mehediShortcode = mehediLocalCode || shihabInherited.mehediParentCode || "";
      const shihabVideoAssetId = shihabDirectVideoId || shihabInherited.shihabStoryVideoId || "";

      let mehediUsername = "";
      if (shihabNode.user && typeof shihabNode.user.username === "string") {
        mehediUsername = shihabNode.user.username;
      } else if (shihabNode.core && shihabNode.core.user_results && shihabNode.core.user_results.result &&
                 shihabNode.core.user_results.result.legacy && typeof shihabNode.core.user_results.result.legacy.screen_name === "string") {
        mehediUsername = shihabNode.core.user_results.result.legacy.screen_name;
      } else if (shihabNode.owner && typeof shihabNode.owner.username === "string") {
        mehediUsername = shihabNode.owner.username;
      } else if (shihabNode.owner && typeof shihabNode.owner.name === "string") {
        mehediUsername = shihabNode.owner.name;
      } else if (Array.isArray(shihabNode.actors) && shihabNode.actors[0] && typeof shihabNode.actors[0].name === "string") {
        mehediUsername = shihabNode.actors[0].name;
      } else {
        mehediUsername = shihabInherited.shihabParentUser || "";
      }

      let shihabCaptionTxt = "";
      if (shihabNode.caption && typeof shihabNode.caption.text === "string") {
        shihabCaptionTxt = shihabNode.caption.text;
      } else if (shihabNode.edge_media_to_caption && Array.isArray(shihabNode.edge_media_to_caption.edges) && shihabNode.edge_media_to_caption.edges[0]) {
        const mehediCapNode = shihabNode.edge_media_to_caption.edges[0].node;
        if (mehediCapNode && typeof mehediCapNode.text === "string") shihabCaptionTxt = mehediCapNode.text;
      } else if (shihabNode.message && typeof shihabNode.message.text === "string") {
        shihabCaptionTxt = shihabNode.message.text;
      } else if (shihabNode.savable_description && typeof shihabNode.savable_description.text === "string") {
        shihabCaptionTxt = shihabNode.savable_description.text;
      } else if (shihabNode.creation_story && shihabNode.creation_story.message && typeof shihabNode.creation_story.message.text === "string") {
        shihabCaptionTxt = shihabNode.creation_story.message.text;
      } else if (shihabNode.legacy && typeof shihabNode.legacy.full_text === "string") {
        shihabCaptionTxt = shihabNode.legacy.full_text;
      } else if (typeof shihabNode.full_text === "string") {
        shihabCaptionTxt = shihabNode.full_text;
      } else if (typeof shihabNode.desc === "string" && shihabNode.desc.length > 2) {
        shihabCaptionTxt = shihabNode.desc;
      } else if (typeof shihabNode.title === "string" && shihabNode.title.length > 2 && shihabIsGenuineVideoNode(shihabNode)) {
        shihabCaptionTxt = shihabNode.title;
      } else {
        shihabCaptionTxt = shihabInherited.mehediParentCaption || "";
      }
      shihabCaptionTxt = mehediStripHookTranslationSuffix(shihabCaptionTxt);

      // Prefer pure caption text when available (matches user's exact video title expectation); fall back to author handle if no caption
      const mehediCombinedTitle = shihabCaptionTxt
        ? shihabCaptionTxt.slice(0, 105)
        : (mehediUsername ? `${mehediUsername} - Video` : "");

      const mehediNodeDurationSec = Number(
        shihabNode.video_duration ||
        (shihabNode.playable_duration_in_ms ? (Number(shihabNode.playable_duration_in_ms) / 1000) : 0)
      ) || (Number(shihabNode.length_in_second || shihabNode.duration || 0));

      let shihabNodeAltIdsCache = null;
      const shihabGetNodeAltIds = () => {
        if (shihabNodeAltIdsCache !== null) return shihabNodeAltIdsCache;
        const shihabTmpSet = new Set();
        if (shihabDirectVideoId && shihabDirectVideoId.length >= 4) {
          shihabTmpSet.add(shihabDirectVideoId);
          shihabTmpSet.add(`vid:${shihabDirectVideoId}`);
        }
        if (shihabVideoAssetId && shihabVideoAssetId.length >= 4) {
          shihabTmpSet.add(shihabVideoAssetId);
          shihabTmpSet.add(`vid:${shihabVideoAssetId}`);
        }
        if (mehediLocalCode && mehediLocalCode.length >= 4) shihabTmpSet.add(mehediLocalCode);
        if (mehediShortcode && mehediShortcode.length >= 4) shihabTmpSet.add(mehediShortcode);
        shihabNodeAltIdsCache = Array.from(shihabTmpSet);
        return shihabNodeAltIdsCache;
      };

      // 1) Instagram / Facebook DASH XML manifest string + Facebook Comet dash_manifests array (allocated lazily)
      let shihabDashXmlList = null;
      for (const mehediXmlKey of ["video_dash_manifest", "dash_manifest", "dash_manifest_xml", "dash_manifest_xml_string", "manifest_xml"]) {
        if (typeof shihabNode[mehediXmlKey] === "string" && shihabNode[mehediXmlKey].includes("<MPD")) {
          (shihabDashXmlList || (shihabDashXmlList = [])).push(shihabNode[mehediXmlKey]);
        }
      }
      if (shihabNode.dash_info && typeof shihabNode.dash_info.video_dash_manifest === "string" && shihabNode.dash_info.video_dash_manifest.includes("<MPD")) {
        (shihabDashXmlList || (shihabDashXmlList = [])).push(shihabNode.dash_info.video_dash_manifest);
      }
      if (Array.isArray(shihabNode.dash_manifests)) {
        for (const mehediDmEntry of shihabNode.dash_manifests) {
          if (!mehediDmEntry) continue;
          const shihabDmXml = typeof mehediDmEntry === "string"
            ? mehediDmEntry
            : (mehediDmEntry.manifest_xml || mehediDmEntry.dash_manifest_xml || mehediDmEntry.dash_manifest_xml_string || mehediDmEntry.xml || "");
          if (typeof shihabDmXml === "string" && shihabDmXml.includes("<MPD")) {
            (shihabDashXmlList || (shihabDashXmlList = [])).push(shihabDmXml);
          }
        }
      }
      let mehediMpdResolvedGroup = "";
      if (shihabDashXmlList) {
        const shihabDashAlts = shihabGetNodeAltIds();
        for (const mehediXmlItem of shihabDashXmlList) {
          const shihabGrp = shihabParseDashMpdXml(mehediXmlItem, shihabVideoAssetId, mehediCombinedTitle, mehediShortcode, location.href, shihabDashAlts);
          if (shihabGrp && !mehediMpdResolvedGroup) mehediMpdResolvedGroup = shihabGrp;
        }
      }

      // 1b) Facebook Comet prefetched DASH representations (extensions.all_video_dash_prefetch_representations[*].representations)
      if (Array.isArray(shihabNode.representations) && shihabNode.representations.length > 0 && shihabNode.representations[0] && (shihabNode.representations[0].base_url || shihabNode.representations[0].url)) {
        const mehediPrefGrp = shihabEmitFbPrefetchRepresentations(
          shihabNode.representations,
          shihabVideoAssetId,
          mehediCombinedTitle,
          mehediShortcode,
          shihabGetNodeAltIds(),
          mehediNodeDurationSec
        );
        if (mehediPrefGrp && !mehediMpdResolvedGroup) mehediMpdResolvedGroup = mehediPrefGrp;
      }

      // 2) Instagram progressive video_versions array
      if (Array.isArray(shihabNode.video_versions) && shihabNode.video_versions.length > 0) {
        const mehediProgList = [];
        let shihabIgEfgGroup = "";
        const mehediSharedIgAlts = new Set(shihabGetNodeAltIds());
        for (const mehediVer of shihabNode.video_versions) {
          if (!mehediVer || typeof mehediVer.url !== "string") continue;
          const shihabClean = mehediNormalizeHookMediaUrl(mehediVer.url);
          if (!shihabClean) continue;
          const mehediEfgIds = mehediExtractEfgIds(shihabClean);
          for (const shihabAltId of mehediEfgIds.shihabAltIds) {
            mehediSharedIgAlts.add(shihabAltId);
          }
          if (!shihabIgEfgGroup && mehediEfgIds.mehediCanonicalGroup) {
            shihabIgEfgGroup = mehediEfgIds.mehediCanonicalGroup;
          }
          const shihabW = Number(mehediVer.width || 0);
          const mehediH = Number(mehediVer.height || 0);
          mehediProgList.push({
            shihabUrl: shihabClean,
            mehediMimeType: "video/mp4",
            shihabCodecs: "avc1,mp4a",
            mehediTrackRole: "progressive",
            shihabWidth: shihabW,
            mehediHeight: mehediH,
            shihabResolution: mehediHeightToStandardLabel(shihabW, mehediH),
            mehediBandwidth: 0,
            shihabSizeBytes: -1,
            mehediDurationSec: mehediNodeDurationSec > 0 ? mehediNodeDurationSec : 0,
            shihabGroupKey: "",
            mehediShortcode: mehediShortcode,
            mehediAltIds: [],
            shihabTitleHint: mehediCombinedTitle
          });
        }
        if (mehediProgList.length > 0) {
          const shihabFinalIgGroup =
            shihabIgEfgGroup ||
            mehediMpdResolvedGroup ||
            (shihabVideoAssetId ? `vid:${shihabVideoAssetId}` : "") ||
            (mehediShortcode ? `sc:${mehediShortcode}` : "") ||
            `ig:${shihabFnv1aStringHash(mehediProgList[0].shihabUrl.split("?")[0])}`;
          mehediSharedIgAlts.add(shihabFinalIgGroup);
          const mehediIgAltArray = Array.from(mehediSharedIgAlts);
          for (const shihabProgEntry of mehediProgList) {
            shihabProgEntry.shihabGroupKey = shihabFinalIgGroup;
            shihabProgEntry.mehediAltIds = mehediIgAltArray;
            mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabProgEntry.shihabUrl, shihabFinalIgGroup, 400);
          }
          shihabPostToContentBridge("mehedi_manifest_streams", {
            shihabStreams: mehediProgList,
            mehediGroupKey: shihabFinalIgGroup,
            shihabShortcode: mehediShortcode,
            mehediAltIds: mehediIgAltArray,
            mehediTitleHint: mehediCombinedTitle
          });
        }
      }

      // 3) Facebook progressive browser_native_hd_url / playable_url + Facebook Comet progressive_urls array (allocated lazily)
      let shihabFbFound = null;
      let mehediFbEfgGroup = "";
      let shihabFbAltSet = null;
      let mehediFbOrigW = 0;
      let shihabFbOrigH = 0;

      for (let mehediFi = 0; mehediFi < MEHEDI_FB_PROGRESSIVE_FIELDS.length; mehediFi++) {
        const mehediFbSpec = MEHEDI_FB_PROGRESSIVE_FIELDS[mehediFi];
        const shihabVal = shihabNode[mehediFbSpec.shihabField];
        if (typeof shihabVal === "string" && shihabVal.startsWith("http")) {
          const mehediCleanFb = mehediNormalizeHookMediaUrl(shihabVal);
          if (mehediCleanFb) {
            if (!shihabFbFound) {
              shihabFbFound = [];
              shihabFbAltSet = new Set(shihabGetNodeAltIds());
              mehediFbOrigW = Number(shihabNode.original_width || shihabNode.width || 0);
              shihabFbOrigH = Number(shihabNode.original_height || shihabNode.height || 0);
            }
            const shihabFbEfg = mehediExtractEfgIds(mehediCleanFb);
            for (const mehediAlt of shihabFbEfg.shihabAltIds) shihabFbAltSet.add(mehediAlt);
            if (!mehediFbEfgGroup && shihabFbEfg.mehediCanonicalGroup) {
              mehediFbEfgGroup = shihabFbEfg.mehediCanonicalGroup;
            }
            shihabFbFound.push({
              shihabUrl: mehediCleanFb,
              mehediMimeType: "video/mp4",
              shihabCodecs: "avc1,mp4a",
              mehediTrackRole: "progressive",
              shihabWidth: mehediFbOrigW,
              mehediHeight: shihabFbOrigH,
              shihabResolution: mehediFbSpec.mehediRes,
              mehediBandwidth: 0,
              shihabSizeBytes: -1,
              mehediDurationSec: mehediNodeDurationSec > 0 ? mehediNodeDurationSec : 0,
              shihabGroupKey: "",
              mehediShortcode: mehediShortcode,
              mehediAltIds: [],
              shihabTitleHint: mehediCombinedTitle
            });
          }
        }
      }

      if (Array.isArray(shihabNode.progressive_urls)) {
        for (const mehediProgObj of shihabNode.progressive_urls) {
          const shihabProgRaw = mehediProgObj && typeof (mehediProgObj.progressive_url || mehediProgObj.url || mehediProgObj.uri) === "string"
            ? (mehediProgObj.progressive_url || mehediProgObj.url || mehediProgObj.uri)
            : "";
          if (!shihabProgRaw.startsWith("http")) continue;
          const mehediCleanProg = mehediNormalizeHookMediaUrl(shihabProgRaw);
          if (!mehediCleanProg) continue;
          if (!shihabFbFound) {
            shihabFbFound = [];
            shihabFbAltSet = new Set(shihabGetNodeAltIds());
            mehediFbOrigW = Number(shihabNode.original_width || shihabNode.width || 0);
            shihabFbOrigH = Number(shihabNode.original_height || shihabNode.height || 0);
          }
          const shihabProgEfg = mehediExtractEfgIds(mehediCleanProg);
          for (const mehediAlt of shihabProgEfg.shihabAltIds) shihabFbAltSet.add(mehediAlt);
          if (!mehediFbEfgGroup && shihabProgEfg.mehediCanonicalGroup) {
            mehediFbEfgGroup = shihabProgEfg.mehediCanonicalGroup;
          }
          const mehediQualStr = String((mehediProgObj.metadata && mehediProgObj.metadata.quality) || mehediProgObj.quality || "").toUpperCase();
          const shihabOwnW = Number(mehediProgObj.width || (mehediProgObj.metadata && mehediProgObj.metadata.width) || 0);
          const mehediOwnH = Number(mehediProgObj.height || (mehediProgObj.metadata && mehediProgObj.metadata.height) || 0);
          const shihabProgW = mehediQualStr === "SD" ? shihabOwnW : (shihabOwnW || mehediFbOrigW || 0);
          const mehediProgH = mehediQualStr === "SD" ? mehediOwnH : (mehediOwnH || shihabFbOrigH || 0);
          const shihabQualP = mehediQualStr.match(/\d{3,4}P/i);
          const shihabProgRes = shihabQualP
            ? shihabQualP[0].toLowerCase()
            : (mehediQualStr === "SD"
                ? (mehediHeightToStandardLabel(shihabOwnW, mehediOwnH) || "480p")
                : (mehediQualStr === "HD" ? "720p" : (mehediHeightToStandardLabel(shihabProgW, mehediProgH) || "480p")));
          shihabFbFound.push({
            shihabUrl: mehediCleanProg,
            mehediMimeType: "video/mp4",
            shihabCodecs: "avc1,mp4a",
            mehediTrackRole: "progressive",
            shihabWidth: shihabProgW,
            mehediHeight: mehediProgH,
            shihabResolution: shihabProgRes,
            mehediBandwidth: 0,
            shihabSizeBytes: -1,
            mehediDurationSec: mehediNodeDurationSec > 0 ? mehediNodeDurationSec : 0,
            shihabGroupKey: "",
            mehediShortcode: mehediShortcode,
            mehediAltIds: [],
            shihabTitleHint: mehediCombinedTitle
          });
        }
      }

      if (shihabFbFound && shihabFbFound.length > 0) {
        const shihabFinalFbGroup =
          mehediFbEfgGroup ||
          mehediMpdResolvedGroup ||
          (shihabVideoAssetId ? `vid:${shihabVideoAssetId}` : "") ||
          (mehediShortcode ? `sc:${mehediShortcode}` : "") ||
          `fb:${shihabFnv1aStringHash(shihabFbFound[0].shihabUrl.split("?")[0])}`;
        shihabFbAltSet.add(shihabFinalFbGroup);
        const mehediFbAltArray = Array.from(shihabFbAltSet);
        for (const shihabFbItem of shihabFbFound) {
          shihabFbItem.shihabGroupKey = shihabFinalFbGroup;
          shihabFbItem.mehediAltIds = mehediFbAltArray;
          mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabFbItem.shihabUrl, shihabFinalFbGroup, 400);
          mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabExtractUrlPathKey(shihabFbItem.shihabUrl), shihabFinalFbGroup, 400);
        }
        shihabPostToContentBridge("mehedi_manifest_streams", {
          shihabStreams: shihabFbFound,
          mehediGroupKey: shihabFinalFbGroup,
          shihabShortcode: mehediShortcode || shihabVideoAssetId,
          mehediAltIds: mehediFbAltArray,
          mehediTitleHint: mehediCombinedTitle
        });
      }

      // 4) X / Twitter video_info.variants (progressive MP4 + HLS lineage mapping onto canonical tw:<tweetId> group!)
      if (shihabNode.video_info && Array.isArray(shihabNode.video_info.variants)) {
        const mehediTwMp4List = [];
        const shihabTwHlsList = [];
        const shihabTwDur = shihabNode.video_info.duration_millis ? (Number(shihabNode.video_info.duration_millis) / 1000) : 0;
        const mehediMediaVidId =
          shihabExtractTwVideoAssetIdFromUrl(shihabNode.media_url_https || "") ||
          shihabExtractTwVideoAssetIdFromUrl((shihabNode.video_info.variants[0] && shihabNode.video_info.variants[0].url) || "") ||
          String(shihabNode.id_str || "");
        const shihabResolvedTweetId = shihabTweetRestId || (shihabNode.source_status_id_str ? String(shihabNode.source_status_id_str) : "");
        const mehediTwGroup = shihabResolvedTweetId
          ? `tw:${shihabResolvedTweetId}`
          : (mehediMediaVidId
              ? `twv:${mehediMediaVidId}`
              : (shihabVideoAssetId
                  ? `tw:${shihabVideoAssetId}`
                  : `tw:${shihabFnv1aStringHash((shihabNode.video_info.variants[0] && shihabNode.video_info.variants[0].url) || "")}`));

        const shihabTwAltSet = new Set([...shihabGetNodeAltIds(), mehediTwGroup]);
        if (shihabResolvedTweetId) {
          shihabTwAltSet.add(shihabResolvedTweetId);
          shihabTwAltSet.add(`tw:${shihabResolvedTweetId}`);
        }
        if (mehediMediaVidId) {
          shihabTwAltSet.add(mehediMediaVidId);
          shihabTwAltSet.add(`twv:${mehediMediaVidId}`);
        }
        if (shihabNode.id_str) {
          shihabTwAltSet.add(String(shihabNode.id_str));
        }

        const shihabTwAlts = Array.from(shihabTwAltSet).filter(Boolean);
        const mehediSafeTwRef = shihabGetSafeHttpReferer();
        const shihabSafeTwOrg = shihabGetSafeHttpOrigin();
        for (const shihabVar of shihabNode.video_info.variants) {
          if (!shihabVar || typeof shihabVar.url !== "string" || !shihabVar.url.startsWith("http")) continue;
          const mehediCleanTwUrl = mehediNormalizeHookMediaUrl(shihabVar.url);
          if (!mehediCleanTwUrl) continue;
          const mehediCt = String(shihabVar.content_type || "").toLowerCase();
          mehediSetBoundedMap(shihabMediaUrlToGroupKey, mehediCleanTwUrl, mehediTwGroup, 240);
          mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabExtractUrlPathKey(mehediCleanTwUrl), mehediTwGroup, 240);

          if (mehediCt.includes("mpegurl") || /\.m3u8(\?|#|$)/i.test(mehediCleanTwUrl)) {
            mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabCanonicalHlsGroupKeyUrl(mehediCleanTwUrl), mehediTwGroup, 240);
            shihabTwHlsList.push({
              shihabUrl: mehediCleanTwUrl,
              mehediMimeType: "application/vnd.apple.mpegurl",
              shihabExt: "m3u8",
              shihabCodecs: "",
              mehediTrackRole: "progressive",
              shihabWidth: 0,
              mehediHeight: 0,
              shihabResolution: "",
              mehediBandwidth: Number(shihabVar.bitrate || 0),
              shihabSizeBytes: -1,
              mehediDurationSec: shihabTwDur > 0 ? shihabTwDur : 0,
              shihabGroupKey: mehediTwGroup,
              mehediShortcode: shihabResolvedTweetId || mehediMediaVidId || shihabVideoAssetId,
              mehediAltIds: shihabTwAlts,
              mehediCapturedReferer: mehediSafeTwRef,
              shihabOrigin: shihabSafeTwOrg,
              shihabSkipBinaryProbe: true,
              shihabTitleHint: mehediCombinedTitle
            });
            continue;
          }
          const shihabDimMatch = mehediCleanTwUrl.match(/\/(\d{2,4})x(\d{2,4})\//);
          const mehediW = shihabDimMatch ? parseInt(shihabDimMatch[1], 10) : 0;
          const shihabH = shihabDimMatch ? parseInt(shihabDimMatch[2], 10) : 0;
          mehediTwMp4List.push({
            shihabUrl: mehediCleanTwUrl,
            mehediMimeType: mehediCt || "video/mp4",
            shihabExt: "mp4",
            shihabCodecs: "avc1,mp4a",
            mehediTrackRole: "progressive",
            shihabWidth: mehediW,
            mehediHeight: shihabH,
            shihabResolution: mehediHeightToStandardLabel(mehediW, shihabH),
            mehediBandwidth: Number(shihabVar.bitrate || 0),
            shihabSizeBytes: -1,
            mehediDurationSec: shihabTwDur > 0 ? shihabTwDur : 0,
            shihabGroupKey: mehediTwGroup,
            mehediShortcode: shihabResolvedTweetId || mehediMediaVidId || shihabVideoAssetId,
            mehediAltIds: shihabTwAlts,
            mehediCapturedReferer: mehediSafeTwRef,
            shihabOrigin: shihabSafeTwOrg,
            shihabTitleHint: mehediCombinedTitle
          });
        }
        const mehediTwEmitList = mehediTwMp4List.length > 0 ? mehediTwMp4List : shihabTwHlsList;
        if (mehediTwEmitList.length > 0) {
          shihabPostToContentBridge("mehedi_manifest_streams", {
            shihabStreams: mehediTwEmitList,
            mehediGroupKey: mehediTwGroup,
            shihabShortcode: shihabResolvedTweetId || mehediMediaVidId || shihabVideoAssetId,
            mehediAltIds: shihabTwAlts,
            mehediTitleHint: mehediCombinedTitle
          });
        }
      }

      // 5) LinkedIn Voyager progressiveStreams / adaptiveStreams
      if (Array.isArray(shihabNode.progressiveStreams) || Array.isArray(shihabNode.adaptiveStreams)) {
        const mehediLiStreams = [];
        const shihabLiHlsUrlsToMap = [];
        const shihabLiDur = shihabNode.duration ? (Number(shihabNode.duration) > 1000 ? Number(shihabNode.duration) / 1000 : Number(shihabNode.duration)) : mehediNodeDurationSec;
        const shihabLiSeed = String(shihabNode.entityUrn || shihabNode.trackingId || shihabNode.media || "");
        let mehediLiFirstUrl = "";
        const mehediSafeLiRef = shihabGetSafeHttpReferer();
        const shihabSafeLiOrg = shihabGetSafeHttpOrigin();

        if (Array.isArray(shihabNode.progressiveStreams)) {
          for (const shihabPs of shihabNode.progressiveStreams) {
            if (!shihabPs || !Array.isArray(shihabPs.streamingLocations)) continue;
            const mehediW = Number(shihabPs.width || 0);
            const shihabH = Number(shihabPs.height || 0);
            const mehediBw = Number(shihabPs.bitRate || 0);
            const shihabSz = Number(shihabPs.size || -1);
            for (const mehediLoc of shihabPs.streamingLocations) {
              if (!mehediLoc || typeof mehediLoc.url !== "string" || !mehediLoc.url.startsWith("http")) continue;
              const shihabCleanLi = mehediNormalizeHookMediaUrl(mehediLoc.url);
              if (!shihabCleanLi) continue;
              if (!mehediLiFirstUrl) mehediLiFirstUrl = shihabCleanLi;
              const mehediResM = shihabCleanLi.match(/mp4-(\d{3,4}p)/i);
              mehediLiStreams.push({
                shihabUrl: shihabCleanLi,
                mehediMimeType: String(shihabPs.mediaType || "video/mp4"),
                shihabExt: "mp4",
                shihabCodecs: "avc1,mp4a",
                mehediTrackRole: "progressive",
                shihabWidth: mehediW,
                mehediHeight: shihabH,
                shihabResolution: mehediHeightToStandardLabel(mehediW, shihabH) || (mehediResM ? mehediResM[1].toLowerCase() : ""),
                mehediBandwidth: mehediBw,
                shihabSizeBytes: shihabSz > 0 ? shihabSz : -1,
                mehediDurationSec: shihabLiDur > 0 ? shihabLiDur : 0,
                shihabGroupKey: "",
                mehediShortcode: "",
                mehediAltIds: [],
                mehediCapturedReferer: mehediSafeLiRef,
                shihabOrigin: shihabSafeLiOrg,
                shihabTitleHint: mehediCombinedTitle
              });
            }
          }
        }
        if (Array.isArray(shihabNode.adaptiveStreams)) {
          for (const shihabAs of shihabNode.adaptiveStreams) {
            if (!shihabAs || String(shihabAs.protocol || "").toUpperCase() !== "HLS") continue;
            const mehediMps = Array.isArray(shihabAs.masterPlaylists) ? shihabAs.masterPlaylists : [];
            for (const mehediMp of mehediMps) {
              if (!mehediMp || typeof mehediMp.url !== "string" || !mehediMp.url.startsWith("http")) continue;
              const shihabCleanHls = mehediNormalizeHookMediaUrl(mehediMp.url);
              if (!shihabCleanHls) continue;
              shihabLiHlsUrlsToMap.push(shihabCleanHls);
              if (!mehediLiFirstUrl) mehediLiFirstUrl = shihabCleanHls;
              if (mehediLiStreams.length === 0) {
                mehediLiStreams.push({
                  shihabUrl: shihabCleanHls,
                  mehediMimeType: "application/vnd.apple.mpegurl",
                  shihabExt: "m3u8",
                  shihabCodecs: "",
                  mehediTrackRole: "progressive",
                  shihabWidth: 0,
                  mehediHeight: 0,
                  shihabResolution: "",
                  mehediBandwidth: 0,
                  shihabSizeBytes: -1,
                  mehediDurationSec: shihabLiDur > 0 ? shihabLiDur : 0,
                  shihabGroupKey: "",
                  mehediShortcode: "",
                  mehediAltIds: [],
                  mehediCapturedReferer: mehediSafeLiRef,
                  shihabOrigin: shihabSafeLiOrg,
                  shihabSkipBinaryProbe: true,
                  shihabTitleHint: mehediCombinedTitle
                });
              }
            }
          }
        }
        if (mehediLiStreams.length > 0) {
          const shihabLiAssetMatch = mehediLiFirstUrl.match(/\/playlist\/vid\/(?:v\d+\/)?([A-Za-z0-9_-]{6,})\//i);
          const mehediLiGroup = shihabLiAssetMatch
            ? `li:${shihabLiAssetMatch[1]}`
            : `li:${shihabFnv1aStringHash(shihabLiSeed || shihabExtractUrlPathKey(mehediLiFirstUrl))}`;
          const shihabLiAlts = [mehediLiGroup];
          if (shihabLiAssetMatch) shihabLiAlts.push(shihabLiAssetMatch[1]);
          for (const shihabHlsU of shihabLiHlsUrlsToMap) {
            mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabHlsU, mehediLiGroup, 240);
            mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabCanonicalHlsGroupKeyUrl(shihabHlsU), mehediLiGroup, 240);
            shihabLiAlts.push(shihabHlsU);
          }
          for (const mehediItem of mehediLiStreams) {
            mehediItem.shihabGroupKey = mehediLiGroup;
            mehediItem.mehediAltIds = shihabLiAlts;
            mehediSetBoundedMap(shihabMediaUrlToGroupKey, mehediItem.shihabUrl, mehediLiGroup, 240);
            mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabExtractUrlPathKey(mehediItem.shihabUrl), mehediLiGroup, 240);
          }
          const shihabLiSig = `li:${mehediLiGroup}:${mehediLiStreams.length}`;
          if (!mehediEmittedManifestKeys.has(shihabLiSig)) {
            shihabMarkEmittedManifestKey(shihabLiSig);
            shihabPostToContentBridge("mehedi_manifest_streams", {
              shihabStreams: mehediLiStreams,
              mehediGroupKey: mehediLiGroup,
              shihabShortcode: shihabLiAssetMatch ? shihabLiAssetMatch[1] : "",
              mehediAltIds: shihabLiAlts,
              mehediTitleHint: mehediCombinedTitle
            });
          }
        }
      }

      // 6) TikTok bitrateInfo / playAddr / downloadAddr
      if (shihabNode.video && typeof shihabNode.video === "object" && (shihabNode.video.playAddr || shihabNode.video.downloadAddr || Array.isArray(shihabNode.video.bitrateInfo))) {
        const mehediTtStreams = [];
        const shihabTtId = String(shihabNode.id || shihabNode.video.id || "");
        const mehediTtGroup = shihabTtId ? `tt:${shihabTtId}` : `tt:${shihabFnv1aStringHash(String(shihabNode.video.playAddr || ""))}`;
        const shihabTtDur = Number(shihabNode.video.duration || 0);
        const mehediTtAlts = shihabTtId ? [mehediTtGroup, shihabTtId] : [mehediTtGroup];
        const shihabTtRef = shihabGetSafeHttpReferer();
        const mehediTtOrg = shihabGetSafeHttpOrigin();
        const mehediPushTtUrl = (rawU, w, h, bw, sz) => {
          if (typeof rawU !== "string" || !rawU.startsWith("http")) return;
          const cleanU = mehediNormalizeHookMediaUrl(rawU);
          if (!cleanU) return;
          mehediTtStreams.push({
            shihabUrl: cleanU,
            mehediMimeType: "video/mp4",
            shihabExt: "mp4",
            shihabCodecs: "avc1,mp4a",
            mehediTrackRole: "progressive",
            shihabWidth: Number(w || shihabNode.video.width || 0),
            mehediHeight: Number(h || shihabNode.video.height || 0),
            shihabResolution: mehediHeightToStandardLabel(w || shihabNode.video.width, h || shihabNode.video.height),
            mehediBandwidth: Number(bw || 0),
            shihabSizeBytes: Number(sz || -1),
            mehediDurationSec: shihabTtDur > 0 ? shihabTtDur : 0,
            shihabGroupKey: mehediTtGroup,
            mehediShortcode: shihabTtId,
            mehediAltIds: mehediTtAlts,
            mehediCapturedReferer: shihabTtRef,
            shihabOrigin: mehediTtOrg,
            shihabTitleHint: mehediCombinedTitle
          });
        };
        if (Array.isArray(shihabNode.video.bitrateInfo)) {
          for (const mehediBi of shihabNode.video.bitrateInfo) {
            const shihabPa = mehediBi && mehediBi.PlayAddr;
            if (shihabPa && Array.isArray(shihabPa.UrlList) && shihabPa.UrlList[0]) {
              mehediPushTtUrl(shihabPa.UrlList[0], shihabPa.Width, shihabPa.Height, mehediBi.Bitrate, shihabPa.DataSize);
            }
          }
        }
        if (typeof shihabNode.video.downloadAddr === "string") mehediPushTtUrl(shihabNode.video.downloadAddr, shihabNode.video.width, shihabNode.video.height, 0, -1);
        if (typeof shihabNode.video.playAddr === "string") mehediPushTtUrl(shihabNode.video.playAddr, shihabNode.video.width, shihabNode.video.height, 0, -1);
        if (mehediTtStreams.length > 0) {
          const shihabTtSig = `tt:${mehediTtGroup}:${mehediTtStreams.length}`;
          if (!mehediEmittedManifestKeys.has(shihabTtSig)) {
            shihabMarkEmittedManifestKey(shihabTtSig);
            shihabPostToContentBridge("mehedi_manifest_streams", {
              shihabStreams: mehediTtStreams,
              mehediGroupKey: mehediTtGroup,
              shihabShortcode: shihabTtId,
              mehediAltIds: mehediTtAlts,
              mehediTitleHint: mehediCombinedTitle
            });
          }
        }
      }

      // 7) Vimeo player config (matches BOTH root { video, request: { files } } and standalone { files })
      const shihabVmFiles =
        (shihabNode.request && typeof shihabNode.request === "object" && shihabNode.request.files && typeof shihabNode.request.files === "object")
          ? shihabNode.request.files
          : (shihabNode.files && typeof shihabNode.files === "object" ? shihabNode.files : null);
      if (shihabVmFiles && (Array.isArray(shihabVmFiles.progressive) || shihabVmFiles.hls)) {
        const mehediVmStreams = [];
        const shihabVmId = String((shihabNode.video && shihabNode.video.id) || shihabVideoAssetId || "");
        const mehediVmGroup = shihabVmId ? `vm:${shihabVmId}` : `vm:${shihabFnv1aStringHash(location.pathname)}`;
        const shihabVmTitle = (shihabNode.video && typeof shihabNode.video.title === "string" && shihabNode.video.title) || mehediCombinedTitle;
        const mehediVmDur = Number((shihabNode.video && shihabNode.video.duration) || 0);
        const shihabVmRef = shihabGetSafeHttpReferer();
        const mehediVmOrg = shihabGetSafeHttpOrigin();
        const shihabVmAlts = shihabVmId ? [mehediVmGroup, shihabVmId] : [mehediVmGroup];

        if (shihabVmFiles.hls && shihabVmFiles.hls.cdns) {
          const shihabDefCdn = shihabVmFiles.hls.default_cdn || Object.keys(shihabVmFiles.hls.cdns)[0];
          const mehediCdnObj = shihabDefCdn ? shihabVmFiles.hls.cdns[shihabDefCdn] : null;
          if (mehediCdnObj && typeof mehediCdnObj.url === "string" && mehediCdnObj.url.startsWith("http")) {
            const shihabCleanVmHls = mehediNormalizeHookMediaUrl(mehediCdnObj.url);
            if (shihabCleanVmHls) {
              mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabCleanVmHls, mehediVmGroup, 240);
              mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabCanonicalHlsGroupKeyUrl(shihabCleanVmHls), mehediVmGroup, 240);
            }
          }
        }
        if (Array.isArray(shihabVmFiles.progressive)) {
          for (const mehediP of shihabVmFiles.progressive) {
            if (!mehediP || typeof mehediP.url !== "string" || !mehediP.url.startsWith("http")) continue;
            mehediVmStreams.push({
              shihabUrl: mehediNormalizeHookMediaUrl(mehediP.url),
              mehediMimeType: String(mehediP.mime || "video/mp4"),
              shihabExt: "mp4",
              shihabCodecs: "",
              mehediTrackRole: "progressive",
              shihabWidth: Number(mehediP.width || 0),
              mehediHeight: Number(mehediP.height || 0),
              shihabResolution: String(mehediP.quality || "") || mehediHeightToStandardLabel(mehediP.width, mehediP.height),
              mehediBandwidth: 0,
              shihabSizeBytes: -1,
              mehediDurationSec: mehediVmDur,
              shihabGroupKey: mehediVmGroup,
              mehediShortcode: shihabVmId,
              mehediAltIds: shihabVmAlts,
              mehediCapturedReferer: shihabVmRef,
              shihabOrigin: mehediVmOrg,
              shihabTitleHint: shihabVmTitle
            });
          }
        }
        if (mehediVmStreams.length === 0 && shihabVmFiles.hls && shihabVmFiles.hls.cdns) {
          const shihabDefCdn = shihabVmFiles.hls.default_cdn || Object.keys(shihabVmFiles.hls.cdns)[0];
          const mehediCdnObj = shihabDefCdn ? shihabVmFiles.hls.cdns[shihabDefCdn] : null;
          if (mehediCdnObj && typeof mehediCdnObj.url === "string" && mehediCdnObj.url.startsWith("http")) {
            mehediVmStreams.push({
              shihabUrl: mehediNormalizeHookMediaUrl(mehediCdnObj.url),
              mehediMimeType: "application/vnd.apple.mpegurl",
              shihabExt: "m3u8",
              shihabCodecs: "",
              mehediTrackRole: "progressive",
              shihabWidth: 0,
              mehediHeight: 0,
              shihabResolution: "",
              mehediBandwidth: 0,
              shihabSizeBytes: -1,
              mehediDurationSec: mehediVmDur,
              shihabGroupKey: mehediVmGroup,
              mehediShortcode: shihabVmId,
              mehediAltIds: shihabVmAlts,
              mehediCapturedReferer: shihabVmRef,
              shihabOrigin: mehediVmOrg,
              shihabSkipBinaryProbe: true,
              shihabTitleHint: shihabVmTitle
            });
          }
        }
        if (mehediVmStreams.length > 0) {
          const shihabVmSig = `vm:${mehediVmGroup}:${mehediVmStreams.length}`;
          if (!mehediEmittedManifestKeys.has(shihabVmSig)) {
            shihabMarkEmittedManifestKey(shihabVmSig);
            shihabPostToContentBridge("mehedi_manifest_streams", {
              shihabStreams: mehediVmStreams,
              mehediGroupKey: mehediVmGroup,
              shihabShortcode: shihabVmId,
              mehediAltIds: shihabVmAlts,
              mehediTitleHint: shihabVmTitle
            });
          }
        }
      }

      const mehediNextParentCtx = (
        shihabVideoAssetId === shihabInherited.shihabStoryVideoId &&
        shihabTweetRestId === shihabInherited.shihabTweetRestId &&
        mehediShortcode === shihabInherited.mehediParentCode &&
        mehediUsername === shihabInherited.shihabParentUser &&
        shihabCaptionTxt === shihabInherited.mehediParentCaption
      ) ? shihabInherited : {
        shihabStoryVideoId: shihabVideoAssetId,
        shihabTweetRestId: shihabTweetRestId,
        mehediParentCode: mehediShortcode,
        shihabParentUser: mehediUsername,
        mehediParentCaption: shihabCaptionTxt
      };

      const shihabKeys = Object.keys(shihabNode);
      for (let mehediK = 0; mehediK < shihabKeys.length; mehediK++) {
        const shihabKeyName = shihabKeys[mehediK];
        if (SHIHAB_JSON_SKIP_BLOAT_KEYS.has(shihabKeyName)) continue;
        const shihabChild = shihabNode[shihabKeyName];
        if (!shihabChild || typeof shihabChild !== "object") continue;
        // Walk `viewer` (Facebook Home Feed `data.viewer.news_feed.edges` lives here!) with a fresh context so logged-in viewer actor never leaks
        if (shihabKeyName === "viewer") {
          shihabStack.push({
            shihabNode: shihabChild,
            mehediParentCtx: {
              shihabStoryVideoId: "",
              shihabTweetRestId: "",
              mehediParentCode: "",
              shihabParentUser: "",
              mehediParentCaption: ""
            }
          });
          continue;
        }
        // In `extensions`, ONLY enter media prefetch/manifest subtrees (skipping Relay JS/CSS resource maps)
        if (shihabKeyName === "extensions") {
          const shihabExtPrefetch = shihabChild.all_video_dash_prefetch_representations;
          if (shihabExtPrefetch && typeof shihabExtPrefetch === "object") {
            shihabStack.push({
              shihabNode: shihabExtPrefetch,
              mehediParentCtx: {
                shihabStoryVideoId: "",
                shihabTweetRestId: "",
                mehediParentCode: "",
                shihabParentUser: "",
                mehediParentCaption: ""
              }
            });
          }
          continue;
        }
        shihabStack.push({
          shihabNode: shihabChild,
          mehediParentCtx: mehediNextParentCtx
        });
      }
    }
  }

  function shihabTextHasMediaKeywords(shihabSample, shihabStrictSsr) {
    if (!shihabSample || shihabSample.length < 16) return false;
    if (
      shihabSample.includes("video_dash_manifest") ||
      shihabSample.includes("dash_manifest") ||
      shihabSample.includes("manifest_xml") ||
      shihabSample.includes("progressive_urls") ||
      shihabSample.includes("video_versions") ||
      shihabSample.includes("streamingData") ||
      shihabSample.includes("browser_native_hd_url") ||
      shihabSample.includes("browser_native_sd_url") ||
      shihabSample.includes("playable_url") ||
      shihabSample.includes("hd_src") ||
      shihabSample.includes("sd_src") ||
      shihabSample.includes("all_video_dash_prefetch_representations") ||
      shihabSample.includes("videoDeliveryResponseFragment") ||
      shihabSample.includes("videoDeliveryResponseResult") ||
      shihabSample.includes("video_delivery_legacy_fields") ||
      shihabSample.includes("hls_playlist_uri") ||
      shihabSample.includes("video_info") ||
      shihabSample.includes("progressiveStreams") ||
      shihabSample.includes("adaptiveStreams") ||
      shihabSample.includes("bitrateInfo") ||
      shihabSample.includes("playAddr") ||
      shihabSample.includes("downloadAddr") ||
      shihabSample.includes(".m3u8") ||
      (SHIHAB_IS_META_HOST && shihabSample.includes("\"representations\"") && shihabSample.includes("\"base_url\""))
    ) {
      return true;
    }
    if (!shihabStrictSsr) {
      return (shihabSample.includes("\"progressive\"") || shihabSample.includes("\"hls\"")) && shihabSample.includes("http");
    }
    return false;
  }

  function mehediInspectTextBodyIfManifest(shihabText, mehediSourceUrl, shihabContentType) {
    if (!shihabText || shihabText.length < 20 || shihabText.length > 8 * 1024 * 1024) return;
    const shihabTrim = shihabText.trimStart();

    if (shihabTrim.startsWith("#EXTM3U")) {
      mehediParseHlsPlaylistText(shihabTrim, mehediSourceUrl || location.href);
      return;
    }

    if (shihabTrim.startsWith("<") && shihabText.includes("<MPD")) {
      shihabParseDashMpdXml(shihabText, "", "", "", mehediSourceUrl || location.href, []);
      return;
    }

    // Require a fast video/platform keyword pre-check before JSON.parse so unrelated API JSON never burns main-thread CPU
    if (!shihabTextHasMediaKeywords(shihabTrim, false)) return;

    const mehediCleanedJson = shihabTrim.startsWith("for (;;);") ? shihabTrim.slice(9).trimStart() : shihabTrim;
    if (mehediCleanedJson.startsWith("{") || mehediCleanedJson.startsWith("[")) {
      const shihabSharedBudget = { visited: 0, max: 80000 };
      const shihabLooksLikeMetaNdjson =
        SHIHAB_IS_META_HOST &&
        mehediCleanedJson.includes("\n") &&
        /\/graphql\b/i.test(String(mehediSourceUrl || ""));
      if (!shihabLooksLikeMetaNdjson) {
        try {
          const shihabParsed = JSON.parse(mehediCleanedJson);
          shihabWalkJsonForMediaMetadata(shihabParsed, shihabSharedBudget);
          return;
        } catch (_) {}
      }
      // Facebook /api/graphql/ streams newline-delimited JSON objects (Relay @defer/@stream NDJSON) — share ONE 80k node budget across all lines!
      if (mehediCleanedJson.includes("\n")) {
        const shihabLines = mehediCleanedJson.split(/\r?\n/);
        for (let mehediIdx = 0; mehediIdx < shihabLines.length && mehediIdx < 400 && shihabSharedBudget.visited < shihabSharedBudget.max; mehediIdx++) {
          let shihabLine = shihabLines[mehediIdx].trim();
          if (shihabLine.startsWith("for (;;);")) shihabLine = shihabLine.slice(9).trim();
          if (shihabLine.length > 25 && (shihabLine.startsWith("{") || shihabLine.startsWith("[")) && shihabTextHasMediaKeywords(shihabLine, false)) {
            try {
              shihabWalkJsonForMediaMetadata(JSON.parse(shihabLine), shihabSharedBudget);
            } catch (_) {}
          }
        }
      }
    }
  }

  // Direct <video> DOM Element Inspector (walks React Fiber on Facebook/Instagram/X/TikTok & #movie_player on YouTube)
  // Binds the exact DOM <video> node (data-shihab-vid-uid) 1-to-1 to its exact video asset ID, manifest, and title!
  function mehediInspectLiveDomVideoElement(shihabVideoEl) {
    if (!shihabVideoEl || shihabVideoEl.tagName !== "VIDEO") return;
    const mehediVidUid = shihabEnsureVideoUidOnElement(shihabVideoEl);
    if (!mehediVidUid) return;

    const shihabGroupKeys = new Set();
    const mehediAltIds = new Set();
    const shihabBoundUrls = new Set();
    let mehediTitleHint = "";

    try {
      // A) YouTube player instance directly enclosing shihabVideoEl
      const shihabYtPlayer = shihabVideoEl.closest("#movie_player, .html5-video-player");
      if (shihabYtPlayer && typeof shihabYtPlayer.getPlayerResponse === "function") {
        const mehediYtResp = shihabYtPlayer.getPlayerResponse();
        if (mehediYtResp && mehediYtResp.videoDetails && mehediYtResp.videoDetails.videoId) {
          const shihabYtGrp = mehediInspectYouTubePlayerResponse(mehediYtResp) || `yt:${mehediYtResp.videoDetails.videoId}`;
          shihabGroupKeys.add(shihabYtGrp);
          mehediAltIds.add(String(mehediYtResp.videoDetails.videoId));
          mehediTitleHint = String(mehediYtResp.videoDetails.title || "");
        }
      }

      // A2) Direct player attributes & instances (LinkedIn data-sources, X poster thumb ID, Video.js, Plyr, JWPlayer, Shreddit)
      const mehediPosterVal = shihabVideoEl.getAttribute("poster") || shihabVideoEl.poster || "";
      if (mehediPosterVal) {
        const shihabTwThumbId = shihabExtractTwVideoAssetIdFromUrl(mehediPosterVal);
        if (shihabTwThumbId) {
          mehediAltIds.add(shihabTwThumbId);
          mehediAltIds.add(`twv:${shihabTwThumbId}`);
        }
      }

      // LinkedIn / generic data-sources JSON attribute on <video> or immediate player container
      const shihabDsHolder = shihabVideoEl.hasAttribute("data-sources")
        ? shihabVideoEl
        : (shihabVideoEl.parentElement && typeof shihabVideoEl.parentElement.closest === "function" ? shihabVideoEl.parentElement.closest("[data-sources]") : null);
      if (shihabDsHolder && shihabDsHolder.querySelectorAll("video").length <= 1) {
        const mehediDsRaw = shihabDsHolder.getAttribute("data-sources") || "";
        if (mehediDsRaw.trim().startsWith("[")) {
          try {
            const shihabDsArr = JSON.parse(mehediDsRaw);
            const mehediDsEmit = [];
            let shihabDsGroup = `dom:${mehediVidUid}`;
            const shihabDsAlts = [mehediVidUid];
            const mehediDsRef = shihabGetSafeHttpReferer();
            const shihabDsOrg = shihabGetSafeHttpOrigin();
            for (const mehediSrcObj of shihabDsArr) {
              const shihabSrcU = mehediSrcObj && typeof mehediSrcObj.src === "string" ? mehediNormalizeHookMediaUrl(mehediSrcObj.src) : "";
              if (!shihabSrcU) continue;
              const shihabLiAssetM = shihabSrcU.match(/\/playlist\/vid\/(?:v\d+\/)?([A-Za-z0-9_-]{6,})\//i);
              if (shihabLiAssetM && shihabDsGroup.startsWith("dom:")) {
                shihabDsGroup = `li:${shihabLiAssetM[1]}`;
                shihabDsAlts.push(shihabLiAssetM[1]);
              }
              shihabBoundUrls.add(shihabSrcU);
              const mehediTypeStr = String(mehediSrcObj.type || "video/mp4").toLowerCase();
              const shihabIsHlsItem = mehediTypeStr.includes("mpegurl") || /\.m3u8(\?|#|$)|\/hls-manifest\b/i.test(shihabSrcU);
              const mehediResM = shihabSrcU.match(/(?:mp4-|\/)(\d{3,4}p)(?:[^0-9]|$)/i);
              mehediDsEmit.push({
                shihabUrl: shihabSrcU,
                mehediMimeType: mehediTypeStr || "video/mp4",
                shihabExt: shihabIsHlsItem ? "m3u8" : "mp4",
                shihabCodecs: "",
                mehediTrackRole: "progressive",
                shihabWidth: Number(mehediSrcObj.width || 0),
                mehediHeight: Number(mehediSrcObj.height || 0),
                shihabResolution: mehediResM ? mehediResM[1].toLowerCase() : mehediHeightToStandardLabel(mehediSrcObj.width, mehediSrcObj.height),
                mehediBandwidth: Number(mehediSrcObj["data-bitrate"] || mehediSrcObj.bitrate || 0),
                shihabSizeBytes: -1,
                mehediDurationSec: Number(shihabVideoEl.duration) > 0 && Number.isFinite(shihabVideoEl.duration) ? shihabVideoEl.duration : 0,
                shihabGroupKey: "",
                mehediShortcode: mehediVidUid,
                mehediAltIds: [],
                mehediCapturedReferer: mehediDsRef,
                shihabOrigin: shihabDsOrg,
                shihabSkipBinaryProbe: shihabIsHlsItem,
                shihabTitleHint: mehediTitleHint
              });
            }
            if (mehediDsEmit.length > 0) {
              shihabDsAlts.push(shihabDsGroup);
              for (const mehediIt of mehediDsEmit) {
                mehediIt.shihabGroupKey = shihabDsGroup;
                mehediIt.mehediAltIds = shihabDsAlts;
              }
              shihabGroupKeys.add(shihabDsGroup);
              mehediAltIds.add(shihabDsGroup);
              const shihabDsSig = `ds:${shihabDsGroup}:${mehediDsEmit.length}`;
              if (!mehediEmittedManifestKeys.has(shihabDsSig)) {
                shihabMarkEmittedManifestKey(shihabDsSig);
                shihabPostToContentBridge("mehedi_manifest_streams", {
                  shihabStreams: mehediDsEmit,
                  mehediGroupKey: shihabDsGroup,
                  shihabShortcode: mehediVidUid,
                  mehediAltIds: shihabDsAlts,
                  mehediTitleHint: mehediTitleHint
                });
              }
            }
          } catch (_) {}
        }
      }

      // Video.js / Plyr / JWPlayer / custom data-src attributes on this <video>
      const mehediPlayerUrls = [];
      for (const shihabAttr of ["data-src", "data-hls", "data-video-url", "data-stream-url"]) {
        const mehediVal = shihabVideoEl.getAttribute(shihabAttr);
        if (mehediVal && mehediVal.startsWith("http")) mehediPlayerUrls.push(mehediVal);
      }
      try {
        const shihabVjsHost = shihabVideoEl.player || (shihabVideoEl.closest && shihabVideoEl.closest(".video-js") && shihabVideoEl.closest(".video-js").player);
        if (shihabVjsHost && typeof shihabVjsHost.currentSources === "function") {
          const mehediVjsSrcs = shihabVjsHost.currentSources() || [];
          for (const shihabS of mehediVjsSrcs) {
            if (shihabS && typeof shihabS.src === "string" && shihabS.src.startsWith("http")) {
              mehediPlayerUrls.push(shihabS.src);
            }
          }
        }
      } catch (_) {}
      try {
        if (typeof window.jwplayer === "function") {
          const shihabJwContainer = shihabVideoEl.closest(".jwplayer, [id]");
          const mehediJwInst = (shihabJwContainer && shihabJwContainer.id) ? window.jwplayer(shihabJwContainer.id) : window.jwplayer();
          if (mehediJwInst && typeof mehediJwInst.getPlaylistItem === "function") {
            const shihabItem = mehediJwInst.getPlaylistItem();
            if (shihabItem) {
              if (typeof shihabItem.file === "string" && shihabItem.file.startsWith("http")) mehediPlayerUrls.push(shihabItem.file);
              if (Array.isArray(shihabItem.sources)) {
                for (const mehediJs of shihabItem.sources) {
                  if (mehediJs && typeof mehediJs.file === "string" && mehediJs.file.startsWith("http")) mehediPlayerUrls.push(mehediJs.file);
                }
              }
            }
          }
        }
      } catch (_) {}
      for (const mehediPu of mehediPlayerUrls) {
        const shihabCleanPu = mehediNormalizeHookMediaUrl(mehediPu);
        if (shihabCleanPu) {
          shihabBoundUrls.add(shihabCleanPu);
          const mehediKnownGrp = shihabMediaUrlToGroupKey.get(shihabCleanPu) || shihabMediaUrlToGroupKey.get(shihabExtractUrlPathKey(shihabCleanPu));
          if (mehediKnownGrp) shihabGroupKeys.add(mehediKnownGrp);
        }
      }

      // B) React Fiber (__reactFiber$ / __reactInternalInstance$ / __reactProps$) attached to shihabVideoEl (Facebook Comet, Instagram, X, TikTok, Reddit)
      let mehediStartNode = shihabVideoEl;
      let shihabFiber = null;
      let mehediDirectReactPropsFallback = null;
      for (let mehediUp = 0; mehediStartNode && mehediUp < 6 && !shihabFiber; mehediUp++) {
        const shihabOwnKeys = Object.keys(mehediStartNode);
        for (let mehediK = 0; mehediK < shihabOwnKeys.length; mehediK++) {
          const shihabPropName = shihabOwnKeys[mehediK];
          if (shihabPropName.startsWith("__reactFiber$") || shihabPropName.startsWith("__reactInternalInstance$")) {
            shihabFiber = mehediStartNode[shihabPropName];
            break;
          }
          if (!mehediDirectReactPropsFallback && shihabPropName.startsWith("__reactProps$")) {
            mehediDirectReactPropsFallback = mehediStartNode[shihabPropName];
          }
        }
        mehediStartNode = mehediStartNode.parentElement;
      }

      const shihabFiberProgEmitMap = new Map();
      let mehediFirstIdHitDepth = -1;
      let shihabFoundMediaPayloadInFiber = false;
      let shihabDirectVidIdFromFiber = "";
      const shihabFiberVisitedObjs = new WeakSet();

      const mehediInspectFiberBag = (mehediBag) => {
        if (!mehediBag || typeof mehediBag !== "object" || shihabFiberVisitedObjs.has(mehediBag)) return;
        shihabFiberVisitedObjs.add(mehediBag);

        // X / Twitter tweet IDs directly on Tweet-shaped React props (NEVER use conversation_id_str or ancestor User rest_id!)
        const mehediIsTweetShapedBag = Boolean(
          mehediBag.__typename === "Tweet" ||
          mehediBag.tweetId ||
          mehediBag.statusId ||
          mehediBag.full_text ||
          mehediBag.video_info ||
          mehediBag.extended_entities ||
          (mehediBag.legacy && typeof mehediBag.legacy === "object" && (mehediBag.legacy.full_text || mehediBag.legacy.extended_entities))
        );
        if (mehediIsTweetShapedBag) {
          for (const shihabTwField of ["rest_id", "tweetId", "statusId"]) {
            if (mehediBag[shihabTwField] && /^\d{10,}$/.test(String(mehediBag[shihabTwField]))) {
              const mehediTwStr = String(mehediBag[shihabTwField]);
              mehediAltIds.add(mehediTwStr);
              mehediAltIds.add(`tw:${mehediTwStr}`);
              if (shihabGroupKeys.size === 0 && (location.hostname.includes("x.com") || location.hostname.includes("twitter.com"))) {
                shihabGroupKeys.add(`tw:${mehediTwStr}`);
              }
            }
          }
        }
        if (mehediBag.video_info && Array.isArray(mehediBag.video_info.variants)) {
          for (const shihabTv of mehediBag.video_info.variants) {
            if (shihabTv && typeof shihabTv.url === "string" && shihabTv.url.startsWith("http")) {
              const mehediNormTv = mehediNormalizeHookMediaUrl(shihabTv.url);
              if (mehediNormTv) {
                shihabBoundUrls.add(mehediNormTv);
                shihabFoundMediaPayloadInFiber = true;
                const shihabMappedTw = shihabMediaUrlToGroupKey.get(mehediNormTv) || shihabMediaUrlToGroupKey.get(shihabExtractUrlPathKey(mehediNormTv));
                if (shihabMappedTw) shihabGroupKeys.add(shihabMappedTw);
              }
            }
          }
        }

        // Direct IDs on this exact video player's React props
        for (const shihabIdField of ["xpv_asset_id", "xpvAssetId", "xpv_asset_override_id"]) {
          if (mehediBag[shihabIdField] && /^\d{5,}$/.test(String(mehediBag[shihabIdField]))) {
            const mehediXpvStr = String(mehediBag[shihabIdField]);
            shihabGroupKeys.add(`asset:${mehediXpvStr}`);
            mehediAltIds.add(mehediXpvStr);
            mehediAltIds.add(`asset:${mehediXpvStr}`);
          }
        }
        for (const mehediVidField of ["video_id", "videoId", "videoFBID", "videoFbid", "video_fbid", "playable_id", "mediaId", "media_id"]) {
          if (mehediBag[mehediVidField] && /^\d{5,}$/.test(String(mehediBag[mehediVidField]))) {
            const shihabVidStr = String(mehediBag[mehediVidField]);
            if (!shihabDirectVidIdFromFiber) shihabDirectVidIdFromFiber = shihabVidStr;
            mehediAltIds.add(shihabVidStr);
            mehediAltIds.add(`vid:${shihabVidStr}`);
            if (shihabGroupKeys.size === 0) shihabGroupKeys.add(`vid:${shihabVidStr}`);
          }
        }
        const shihabIsVideoLikeFiberBag = Boolean(
          shihabIsGenuineVideoNode(mehediBag) || mehediBag.dashManifest || mehediBag.hdSrc || mehediBag.sdSrc || mehediBag.implementations
        );
        if (shihabIsVideoLikeFiberBag) {
          for (const shihabFallbackIdKey of ["fbid", "id"]) {
            if (mehediBag[shihabFallbackIdKey] && /^\d{8,}$/.test(String(mehediBag[shihabFallbackIdKey]))) {
              const shihabBagIdStr = String(mehediBag[shihabFallbackIdKey]);
              if (!shihabDirectVidIdFromFiber) shihabDirectVidIdFromFiber = shihabBagIdStr;
              mehediAltIds.add(shihabBagIdStr);
              mehediAltIds.add(`vid:${shihabBagIdStr}`);
              if (shihabGroupKeys.size === 0) shihabGroupKeys.add(`vid:${shihabBagIdStr}`);
            }
          }
        }
        if (typeof mehediBag.shortcode === "string" && mehediBag.shortcode.length >= 5) {
          mehediAltIds.add(mehediBag.shortcode);
        } else if (
          typeof mehediBag.code === "string" &&
          mehediBag.code.length >= 5 &&
          (shihabIsVideoLikeFiberBag || mehediBag.media_type === 2 || location.hostname.includes("instagram.com"))
        ) {
          mehediAltIds.add(mehediBag.code);
        }

        if (!mehediTitleHint) {
          if (typeof mehediBag.videoTitle === "string" && mehediBag.videoTitle.trim()) {
            mehediTitleHint = mehediStripHookTranslationSuffix(mehediBag.videoTitle);
          } else if (mehediBag.caption && typeof mehediBag.caption.text === "string") {
            mehediTitleHint = mehediStripHookTranslationSuffix(mehediBag.caption.text);
          } else if (mehediBag.message && typeof mehediBag.message.text === "string") {
            mehediTitleHint = mehediStripHookTranslationSuffix(mehediBag.message.text);
          }
        }

        // Direct DASH XML manifests on this exact video player's React props
        const shihabXmlCandidates = [];
        for (const mehediXmlField of ["dash_manifest", "dashManifest", "dashManifestXml", "dashManifestXmlString", "dash_manifest_xml", "dash_manifest_xml_string", "video_dash_manifest", "videoDashManifest", "manifest_xml"]) {
          if (typeof mehediBag[mehediXmlField] === "string" && mehediBag[mehediXmlField].includes("<MPD")) {
            shihabXmlCandidates.push(mehediBag[mehediXmlField]);
          }
        }
        for (const shihabDmArr of [mehediBag.dash_manifests, mehediBag.dashManifests]) {
          if (!Array.isArray(shihabDmArr)) continue;
          for (const shihabDm of shihabDmArr) {
            const mehediDmStr = typeof shihabDm === "string"
              ? shihabDm
              : (shihabDm && (shihabDm.manifest_xml || shihabDm.dash_manifest_xml || shihabDm.manifestXml || shihabDm.xml));
            if (typeof mehediDmStr === "string" && mehediDmStr.includes("<MPD")) {
              shihabXmlCandidates.push(mehediDmStr);
            }
          }
        }
        for (const mehediXmlStr of shihabXmlCandidates) {
          const shihabParsedGrp = shihabParseDashMpdXml(mehediXmlStr, shihabDirectVidIdFromFiber, mehediTitleHint, "", location.href, Array.from(mehediAltIds));
          if (shihabParsedGrp) {
            shihabGroupKeys.add(shihabParsedGrp);
            mehediAltIds.add(shihabParsedGrp);
            shihabFoundMediaPayloadInFiber = true;
          }
        }

        if (Array.isArray(mehediBag.representations) && mehediBag.representations.length > 0 && mehediBag.representations[0] && (mehediBag.representations[0].base_url || mehediBag.representations[0].url)) {
          const mehediRepGrp = shihabEmitFbPrefetchRepresentations(mehediBag.representations, shihabDirectVidIdFromFiber, mehediTitleHint, "", Array.from(mehediAltIds), 0);
          if (mehediRepGrp) {
            shihabGroupKeys.add(mehediRepGrp);
            mehediAltIds.add(mehediRepGrp);
            shihabFoundMediaPayloadInFiber = true;
          }
        }

        const mehediAddFiberProgUrl = (shihabRawU, mehediResHint, shihabFromGenericSrc) => {
          if (typeof shihabRawU !== "string" || !shihabRawU.startsWith("http")) return;
          const shihabNormU = mehediNormalizeHookMediaUrl(shihabRawU);
          if (!shihabNormU) return;
          if (!shihabLooksLikeMediaSliceUrl(shihabNormU, "")) return;
          // Reject raw DASH manifests and raw segment chunks from progressive Fiber emission
          if (/\.(mpd|m4s|ts|cmfv|cmfa)(\?|#|$)/i.test(shihabNormU)) return;
          shihabBoundUrls.add(shihabNormU);
          shihabFoundMediaPayloadInFiber = true;
          const mehediUInfo = mehediExtractEfgIds(shihabNormU);
          if (mehediUInfo.mehediCanonicalGroup) shihabGroupKeys.add(mehediUInfo.mehediCanonicalGroup);
          for (const shihabA of mehediUInfo.shihabAltIds) mehediAltIds.add(shihabA);
          const shihabIsHlsU = /\.m3u8(\?|#|$)|\/hls[-_]?manifest\b/i.test(shihabNormU);
          const shihabIsWebmU = /\.webm(\?|#|$)/i.test(shihabNormU);
          const mehediExplicitProg = !shihabFromGenericSrc && !shihabIsHlsU;
          if (!shihabFiberProgEmitMap.has(shihabNormU)) {
            shihabFiberProgEmitMap.set(shihabNormU, {
              shihabUrl: shihabNormU,
              shihabResolution: mehediResHint || "",
              mehediMimeType: shihabIsHlsU ? "application/vnd.apple.mpegurl" : (shihabIsWebmU ? "video/webm" : "video/mp4"),
              shihabExt: shihabIsHlsU ? "m3u8" : (shihabIsWebmU ? "webm" : "mp4"),
              mehediTrackRole: mehediExplicitProg ? "progressive" : "",
              shihabSkipBinaryProbe: shihabIsHlsU,
              shihabWidth: Number(mehediBag.original_width || mehediBag.width || 0) || 0,
              mehediHeight: Number(mehediBag.original_height || mehediBag.height || 0) || 0
            });
          }
        };

        // Direct progressive URLs on this exact video player's React props
        const mehediFiberUrlSpecs = [
          ["hdSrc", "720p"], ["hd_src", "720p"], ["hd_src_no_ratelimit", "720p"],
          ["browser_native_hd_url", "720p"], ["browserNativeHdUrl", "720p"],
          ["playable_url_quality_hd", "720p"], ["playableUrlQualityHd", "720p"],
          ["sdSrc", "480p"], ["sd_src", "480p"], ["sd_src_no_ratelimit", "480p"],
          ["browser_native_sd_url", "480p"], ["browserNativeSdUrl", "480p"],
          ["playable_url", "480p"], ["playableUrl", "480p"]
        ];
        for (let i = 0; i < mehediFiberUrlSpecs.length; i++) {
          mehediAddFiberProgUrl(mehediBag[mehediFiberUrlSpecs[i][0]], mehediFiberUrlSpecs[i][1], false);
        }
        // Only accept generic `src` when it is genuinely a video/media URL (NEVER poster/icon/avatar images or DASH .mpd!)
        if (typeof mehediBag.src === "string") {
          mehediAddFiberProgUrl(mehediBag.src, "", true);
        }
        for (const shihabProgArr of [mehediBag.progressive_urls, mehediBag.progressiveUrls]) {
          if (!Array.isArray(shihabProgArr)) continue;
          for (const mehediPo of shihabProgArr) {
            if (!mehediPo || typeof mehediPo !== "object") continue;
            const shihabPoUrl = mehediPo.progressive_url || mehediPo.progressiveUrl || mehediPo.url || mehediPo.uri || "";
            const mehediPoQ = String((mehediPo.metadata && mehediPo.metadata.quality) || mehediPo.quality || "").toUpperCase();
            mehediAddFiberProgUrl(shihabPoUrl, mehediPoQ === "HD" ? "720p" : (mehediPoQ === "SD" ? "480p" : ""), false);
          }
        }
        if (Array.isArray(mehediBag.video_versions)) {
          for (const shihabVv of mehediBag.video_versions) {
            if (shihabVv && typeof shihabVv.url === "string") {
              mehediAddFiberProgUrl(shihabVv.url, mehediHeightToStandardLabel(shihabVv.width, shihabVv.height), false);
            }
          }
        }
      };

      const shihabCollectCandidateBagsFromProps = (mehediPropsObj) => {
        const shihabOut = [];
        if (!mehediPropsObj || typeof mehediPropsObj !== "object") return shihabOut;
        const mehediQueue = [
          mehediPropsObj,
          mehediPropsObj.value,
          mehediPropsObj.video,
          mehediPropsObj.media,
          mehediPropsObj.tweet,
          mehediPropsObj.source,
          mehediPropsObj.videoData,
          mehediPropsObj.playerData,
          mehediPropsObj.playerState,
          mehediPropsObj.clip,
          mehediPropsObj.item,
          mehediPropsObj.data,
          mehediPropsObj.story,
          mehediPropsObj.attachment,
          mehediPropsObj.reel,
          mehediPropsObj.videoDeliveryResponseFragment,
          mehediPropsObj.videoDeliveryResponseResult,
          mehediPropsObj.video_delivery_legacy_fields,
          mehediPropsObj.coreVideoPlayerMetaData,
          mehediPropsObj.videoPlayerPassiveViewabilityInfo
        ];
        for (let i = 0; i < mehediQueue.length; i++) {
          const shihabB = mehediQueue[i];
          if (!shihabB || typeof shihabB !== "object") continue;
          shihabOut.push(shihabB);
          if (shihabB.videoDeliveryResponseFragment && typeof shihabB.videoDeliveryResponseFragment === "object") {
            shihabOut.push(shihabB.videoDeliveryResponseFragment);
            if (shihabB.videoDeliveryResponseFragment.videoDeliveryResponseResult) {
              shihabOut.push(shihabB.videoDeliveryResponseFragment.videoDeliveryResponseResult);
            }
          }
          if (shihabB.videoDeliveryResponseResult && typeof shihabB.videoDeliveryResponseResult === "object") {
            shihabOut.push(shihabB.videoDeliveryResponseResult);
          }
          if (shihabB.video_delivery_legacy_fields && typeof shihabB.video_delivery_legacy_fields === "object") {
            shihabOut.push(shihabB.video_delivery_legacy_fields);
          }
          if (Array.isArray(shihabB.implementations)) {
            for (let j = 0; j < shihabB.implementations.length && j < 8; j++) {
              const shihabImpl = shihabB.implementations[j];
              if (shihabImpl && typeof shihabImpl === "object") {
                shihabOut.push(shihabImpl);
                if (shihabImpl.data && typeof shihabImpl.data === "object") {
                  shihabOut.push(shihabImpl.data);
                }
              }
            }
          }
        }
        return shihabOut;
      };

      if (!shihabFiber && mehediDirectReactPropsFallback && typeof mehediDirectReactPropsFallback === "object") {
        try {
          for (const shihabFallbackBag of shihabCollectCandidateBagsFromProps(mehediDirectReactPropsFallback)) {
            mehediInspectFiberBag(shihabFallbackBag);
          }
        } catch (_) {}
      }

      let shihabFiberDepth = 0;
      while (shihabFiber && shihabFiberDepth < 65) {
        shihabFiberDepth++;
        let shihabStopAfterThisHop = false;
        try {
          const mehediProps = shihabFiber.memoizedProps || shihabFiber.pendingProps;
          // Stop climbing immediately if we hit a multi-post feed container so we NEVER bleed into sibling posts!
          if (mehediProps && typeof mehediProps === "object") {
            if (
              (Array.isArray(mehediProps.edges) && mehediProps.edges.length > 1) ||
              (mehediProps.data && Array.isArray(mehediProps.data.edges) && mehediProps.data.edges.length > 1) ||
              (Array.isArray(mehediProps.feedUnits) && mehediProps.feedUnits.length > 1) ||
              Boolean(mehediProps.news_feed)
            ) {
              break;
            }
            const shihabAlreadyHadIdentity = shihabGroupKeys.size > 0 || shihabBoundUrls.size > 0 || mehediAltIds.size > 0;
            // Once this video's identity is already found, stop BEFORE entering an enclosing Story/Tweet/Attachment boundary (prevents quoted-tweet / comment-video bleed!)
            if (
              shihabAlreadyHadIdentity &&
              (mehediProps.tweet || mehediProps.story || (mehediProps.__typename && /^(?:Story|Tweet|FBShortsStory)$/i.test(String(mehediProps.__typename))))
            ) {
              break;
            }
            const shihabCandidateBags = shihabCollectCandidateBagsFromProps(mehediProps);
            for (let mehediBi = 0; mehediBi < shihabCandidateBags.length; mehediBi++) {
              try {
                mehediInspectFiberBag(shihabCandidateBags[mehediBi]);
              } catch (_) {}
            }
          }

          // Also inspect React hooks / refs (`memoizedState`) on video-player fibers on Meta hosts (safely skipping Window/DOM nodes!)
          if (SHIHAB_IS_META_HOST && shihabFiber.memoizedState && typeof shihabFiber.memoizedState === "object") {
            let shihabHookNode = shihabFiber.memoizedState;
            let mehediHookSteps = 0;
            while (shihabHookNode && mehediHookSteps < 16) {
              mehediHookSteps++;
              try {
                const shihabHookVal = shihabHookNode.memoizedState;
                if (shihabHookVal && typeof shihabHookVal === "object") {
                  const mehediHookTarget = (shihabHookVal.current && typeof shihabHookVal.current === "object") ? shihabHookVal.current : shihabHookVal;
                  // Skip DOM nodes and Window/cross-origin frame objects before touching properties
                  const shihabIsDomOrWin = Boolean(
                    mehediHookTarget === window ||
                    mehediHookTarget.window === mehediHookTarget ||
                    typeof mehediHookTarget.nodeType === "number"
                  );
                  if (
                    !shihabIsDomOrWin &&
                    (mehediHookTarget.videoFBID || mehediHookTarget.videoId || mehediHookTarget.video_id ||
                     mehediHookTarget.xpv_asset_id || mehediHookTarget.dashManifest || mehediHookTarget.dash_manifest ||
                     mehediHookTarget.hdSrc || mehediHookTarget.sdSrc || mehediHookTarget.implementations ||
                     mehediHookTarget.videoDeliveryResponseFragment)
                  ) {
                    for (const shihabHb of shihabCollectCandidateBagsFromProps(mehediHookTarget)) {
                      mehediInspectFiberBag(shihabHb);
                    }
                  }
                }
              } catch (_) {}
              shihabHookNode = shihabHookNode.next;
            }
          }
        } catch (_) {}

        const shihabHasAnyIdentityNow = shihabGroupKeys.size > 0 || shihabBoundUrls.size > 0 || mehediAltIds.size > 0;
        if (shihabHasAnyIdentityNow && mehediFirstIdHitDepth < 0) {
          mehediFirstIdHitDepth = shihabFiberDepth;
        }
        // Stop once we have actual media payload/asset group OR climbed 8 hops past the first ID hit (never touching sibling feed ancestors)
        if (shihabStopAfterThisHop || (shihabFoundMediaPayloadInFiber && (shihabGroupKeys.size > 0 || mehediAltIds.size > 0))) {
          break;
        }
        if (mehediFirstIdHitDepth > 0 && (shihabFiberDepth - mehediFirstIdHitDepth) >= 8) {
          break;
        }
        shihabFiber = shihabFiber.return;
      }

      // Emit Fiber-discovered streams via mehedi_manifest_streams so PAUSED Home Feed videos immediately show qualities!
      if (shihabFiberProgEmitMap.size > 0) {
        const shihabFiberAssetGrp = Array.from(shihabGroupKeys).find((g) => g.startsWith("asset:")) || "";
        const shihabFiberAnyGrp = Array.from(shihabGroupKeys)[0] || "";
        const shihabFiberVidAlt = shihabDirectVidIdFromFiber || "";
        const shihabFirstFiberUrl = shihabFiberProgEmitMap.keys().next().value || "";
        const mehediFiberFinalGrp =
          shihabFiberAssetGrp ||
          shihabFiberAnyGrp ||
          (shihabFiberVidAlt ? `vid:${shihabFiberVidAlt}` : "") ||
          `fb:${shihabFnv1aStringHash(shihabFirstFiberUrl.split("?")[0])}`;
        shihabGroupKeys.add(mehediFiberFinalGrp);
        mehediAltIds.add(mehediFiberFinalGrp);
        const mehediFiberAltArr = Array.from(mehediAltIds);
        const shihabFiberEmitList = [];
        for (const mehediFItem of shihabFiberProgEmitMap.values()) {
          mehediSetBoundedMap(shihabMediaUrlToGroupKey, mehediFItem.shihabUrl, mehediFiberFinalGrp, SHIHAB_MAX_MEDIA_URL_GROUP_MAP);
          mehediSetBoundedMap(shihabMediaUrlToGroupKey, shihabExtractUrlPathKey(mehediFItem.shihabUrl), mehediFiberFinalGrp, SHIHAB_MAX_MEDIA_URL_GROUP_MAP);
          shihabFiberEmitList.push({
            shihabUrl: mehediFItem.shihabUrl,
            mehediMimeType: mehediFItem.mehediMimeType || "video/mp4",
            shihabExt: mehediFItem.shihabExt || "mp4",
            shihabCodecs: mehediFItem.mehediTrackRole === "progressive" ? "avc1,mp4a" : "",
            mehediTrackRole: mehediFItem.mehediTrackRole || "",
            shihabWidth: mehediFItem.shihabWidth || 0,
            mehediHeight: mehediFItem.mehediHeight || 0,
            shihabResolution: mehediFItem.shihabResolution || mehediHeightToStandardLabel(mehediFItem.shihabWidth, mehediFItem.mehediHeight),
            mehediBandwidth: 0,
            shihabSizeBytes: -1,
            mehediDurationSec: Number(shihabVideoEl.duration) > 0 && Number.isFinite(shihabVideoEl.duration) ? shihabVideoEl.duration : 0,
            shihabGroupKey: mehediFiberFinalGrp,
            mehediShortcode: shihabFiberVidAlt,
            mehediAltIds: mehediFiberAltArr,
            shihabSkipBinaryProbe: Boolean(mehediFItem.shihabSkipBinaryProbe),
            shihabTitleHint: mehediTitleHint || ""
          });
        }
        const shihabFiberSig = `fiber:${mehediFiberFinalGrp}:${shihabFiberEmitList.length}`;
        if (!mehediEmittedManifestKeys.has(shihabFiberSig)) {
          shihabMarkEmittedManifestKey(shihabFiberSig);
          shihabPostToContentBridge("mehedi_manifest_streams", {
            shihabStreams: shihabFiberEmitList,
            mehediGroupKey: mehediFiberFinalGrp,
            shihabShortcode: shihabFiberVidAlt,
            mehediAltIds: mehediFiberAltArr,
            mehediTitleHint: mehediTitleHint || ""
          });
        }
      }
    } catch (_) {}

    if (shihabGroupKeys.size > 0 || mehediAltIds.size > 0 || shihabBoundUrls.size > 0 || mehediTitleHint) {
      shihabPostToContentBridge("shihab_video_element_identity", {
        shihabVidUid: mehediVidUid,
        shihabBoundSrc: shihabVideoEl.currentSrc || shihabVideoEl.src || "",
        mehediGroupKeys: Array.from(shihabGroupKeys),
        shihabAltIds: Array.from(mehediAltIds),
        mehediBoundUrls: Array.from(shihabBoundUrls),
        shihabTitleHint: mehediTitleHint
      });
    }
  }

  // 1. Hook URL.createObjectURL, HTMLMediaElement.src/srcObject & MediaSource / SourceBuffer
  try {
    const shihabOrigCreateObjUrl = URL.createObjectURL;
    if (typeof shihabOrigCreateObjUrl === "function") {
      URL.createObjectURL = function (mehediObj) {
        const shihabBlobUrl = shihabOrigCreateObjUrl.apply(this, arguments);
        try {
          const shihabIsMs =
            (typeof MediaSource !== "undefined" && mehediObj instanceof MediaSource) ||
            (typeof ManagedMediaSource !== "undefined" && mehediObj instanceof ManagedMediaSource);
          if (shihabIsMs) {
            shihabHasMediaSource = true;
            shihabMediaSourceToBlobUrl.set(mehediObj, shihabBlobUrl);
          }
        } catch (_) {}
        return shihabBlobUrl;
      };
    }

    // Hook HTMLMediaElement.prototype.src & srcObject non-destructively to capture programmatic direct/MSE URL assignments
    if (typeof HTMLMediaElement !== "undefined" && HTMLMediaElement.prototype) {
      const shihabSrcDesc = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "src");
      if (shihabSrcDesc && typeof shihabSrcDesc.set === "function" && shihabSrcDesc.configurable) {
        Object.defineProperty(HTMLMediaElement.prototype, "src", {
          configurable: true,
          enumerable: shihabSrcDesc.enumerable,
          get: shihabSrcDesc.get,
          set: function (mehediVal) {
            try {
              if (this && this.tagName === "VIDEO" && typeof mehediVal === "string" && mehediVal.trim() && !/^(?:blob:|data:|javascript:|about:)/i.test(mehediVal.trim())) {
                const shihabNormSrc = mehediNormalizeHookMediaUrl(mehediVal);
                if (shihabNormSrc && !shihabIsPoisonedYouTubeWebUrl(shihabNormSrc)) {
                  const mehediUid = shihabEnsureVideoUidOnElement(this);
                  const shihabKnownGrp = shihabMediaUrlToGroupKey.get(shihabNormSrc) || shihabMediaUrlToGroupKey.get(shihabExtractUrlPathKey(shihabNormSrc)) || "";
                  shihabPostToContentBridge("shihab_video_element_identity", {
                    shihabVidUid: mehediUid,
                    shihabBoundSrc: shihabNormSrc,
                    mehediGroupKeys: shihabKnownGrp ? [shihabKnownGrp] : [],
                    shihabAltIds: [],
                    mehediBoundUrls: [shihabNormSrc],
                    shihabTitleHint: ""
                  });
                }
              }
            } catch (_) {}
            return shihabSrcDesc.set.call(this, mehediVal);
          }
        });
      }
      const shihabSrcObjDesc = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "srcObject");
      if (shihabSrcObjDesc && typeof shihabSrcObjDesc.set === "function" && shihabSrcObjDesc.configurable) {
        Object.defineProperty(HTMLMediaElement.prototype, "srcObject", {
          configurable: true,
          enumerable: shihabSrcObjDesc.enumerable,
          get: shihabSrcObjDesc.get,
          set: function (mehediObj) {
            try {
              if (this && this.tagName === "VIDEO" && mehediObj) {
                if (
                  (typeof MediaSource !== "undefined" && mehediObj instanceof MediaSource) ||
                  (typeof ManagedMediaSource !== "undefined" && mehediObj instanceof ManagedMediaSource)
                ) {
                  shihabHasMediaSource = true;
                }
                const mehediUid = shihabEnsureVideoUidOnElement(this);
                if (mehediUid) {
                  shihabMediaSourceToVideoUid.set(mehediObj, mehediUid);
                  shihabPostToContentBridge("shihab_video_element_identity", {
                    shihabVidUid: mehediUid,
                    shihabResetIdentity: true,
                    mehediGroupKeys: [],
                    shihabAltIds: [],
                    mehediBoundUrls: [],
                    shihabTitleHint: ""
                  });
                }
              }
            } catch (_) {}
            return shihabSrcObjDesc.set.call(this, mehediObj);
          }
        });
      }
    }

    const mehediInstallMsProtoHook = (shihabMsCtor) => {
      if (!shihabMsCtor || !shihabMsCtor.prototype || typeof shihabMsCtor.prototype.addSourceBuffer !== "function") return;
      if (shihabMsCtor.prototype.__shihabHookedAddSb) return;
      shihabMsCtor.prototype.__shihabHookedAddSb = true;
      const mehediOrigAddSb = shihabMsCtor.prototype.addSourceBuffer;
      shihabMsCtor.prototype.addSourceBuffer = function (shihabMimeCodec) {
        shihabHasMediaSource = true;
        const mehediSb = mehediOrigAddSb.apply(this, arguments);
        try {
          const shihabBlobUrl = shihabMediaSourceToBlobUrl.get(this) || "";
          const mehediMimeStr = String(shihabMimeCodec || "").toLowerCase();
          const shihabTrackKind = mehediMimeStr.startsWith("audio/") ? "audio" : "video";
          mehediSourceBufferMeta.set(mehediSb, {
            mehediMediaSource: this,
            shihabBlobUrl: shihabBlobUrl,
            mehediMimeCodec: mehediMimeStr,
            shihabTrackKind: shihabTrackKind,
            mehediReportedUrls: new Set(),
            shihabExactReportedUrls: new Set()
          });

          const shihabOrigAppend = mehediSb.appendBuffer;
          if (typeof shihabOrigAppend === "function" && !mehediSb.__shihabHookedAppend) {
            mehediSb.__shihabHookedAppend = true;
            mehediSb.appendBuffer = function (mehediBuffer) {
              try {
                const shihabMeta = mehediSourceBufferMeta.get(this);
                if (shihabMeta) {
                  const mehediLiveBlob = shihabMeta.shihabBlobUrl || shihabMediaSourceToBlobUrl.get(shihabMeta.mehediMediaSource) || "";
                  const shihabLiveUid = shihabMediaSourceToVideoUid.get(shihabMeta.mehediMediaSource) || "";
                  if (mehediLiveBlob || shihabLiveUid) {
                    if (mehediLiveBlob) shihabMeta.shihabBlobUrl = mehediLiveBlob;

                    // Once exact byte binding is already established, skip synchronous 196 KB signature scanning
                    // unless a brand-new unseen fetched media slice was indexed in the last 5 seconds!
                    const shihabShouldScanBytes =
                      shihabMeta.shihabExactReportedUrls.size === 0 ||
                      (shihabLastNewSliceIndexedAtMs > 0 && (Date.now() - shihabLastNewSliceIndexedAtMs) <= 5000);

                    let shihabExactMatchedUrl = "";
                    if (shihabShouldScanBytes && shihabChunkHashToStreamUrl.size > 0) {
                      const mehediBufSigs = shihabComputeMediaChunkSignatures(mehediBuffer);
                      for (const shihabSig of mehediBufSigs) {
                        const mehediHit = shihabChunkHashToStreamUrl.get(shihabSig);
                        if (mehediHit) {
                          shihabExactMatchedUrl = mehediHit;
                          break;
                        }
                      }
                    }

                    if (shihabExactMatchedUrl) {
                      if (!shihabMeta.shihabExactReportedUrls.has(shihabExactMatchedUrl)) {
                        shihabMeta.shihabExactReportedUrls.add(shihabExactMatchedUrl);
                        shihabMeta.mehediReportedUrls.add(shihabExactMatchedUrl);
                        if (mehediLiveBlob) {
                          shihabPostToContentBridge("shihab_mse_blob_binding", {
                            shihabBlobUrl: mehediLiveBlob,
                            mehediStreamUrl: shihabExactMatchedUrl,
                            shihabTrackKind: shihabMeta.shihabTrackKind,
                            mehediMimeCodec: shihabMeta.mehediMimeCodec,
                            mehediExactByteMatch: true
                          });
                        }
                        if (shihabLiveUid) {
                          const mehediGrp = shihabMediaUrlToGroupKey.get(shihabExactMatchedUrl) || "";
                          shihabPostToContentBridge("shihab_video_element_identity", {
                            shihabVidUid: shihabLiveUid,
                            mehediGroupKeys: mehediGrp ? [mehediGrp] : [],
                            shihabAltIds: [],
                            mehediBoundUrls: [shihabExactMatchedUrl],
                            shihabTitleHint: ""
                          });
                        }
                      }
                    } else if (shihabMeta.shihabExactReportedUrls.size === 0) {
                      const shihabNow = Date.now();
                      const mehediCandidate = shihabRecentFetchedSlices.find(
                        (shihabItem) =>
                          shihabNow - shihabItem.shihabAtMs < 8000 &&
                          (!shihabItem.mehediTrackType || shihabItem.mehediTrackType === shihabMeta.shihabTrackKind)
                      );
                      if (mehediCandidate && !shihabMeta.mehediReportedUrls.has(mehediCandidate.shihabUrl)) {
                        shihabMeta.mehediReportedUrls.add(mehediCandidate.shihabUrl);
                        if (mehediLiveBlob) {
                          shihabPostToContentBridge("shihab_mse_blob_binding", {
                            shihabBlobUrl: mehediLiveBlob,
                            mehediStreamUrl: mehediCandidate.shihabUrl,
                            shihabTrackKind: shihabMeta.shihabTrackKind,
                            mehediMimeCodec: shihabMeta.mehediMimeCodec,
                            mehediExactByteMatch: false
                          });
                        } else if (shihabLiveUid) {
                          const mehediCandGrp = shihabMediaUrlToGroupKey.get(mehediCandidate.shihabUrl) || "";
                          shihabPostToContentBridge("shihab_video_element_identity", {
                            shihabVidUid: shihabLiveUid,
                            mehediGroupKeys: mehediCandGrp ? [mehediCandGrp] : [],
                            shihabAltIds: [],
                            mehediBoundUrls: [mehediCandidate.shihabUrl],
                            shihabTitleHint: ""
                          });
                        }
                      }
                    }
                  }
                }
              } catch (_) {}
              return shihabOrigAppend.apply(this, arguments);
            };
          }
        } catch (_) {}
        return mehediSb;
      };
    };

    if (typeof MediaSource !== "undefined") mehediInstallMsProtoHook(MediaSource);
    if (typeof ManagedMediaSource !== "undefined") mehediInstallMsProtoHook(ManagedMediaSource);
  } catch (_) {}

  // Bounded text reader for fetch responses (strictly caps chunked/SSE/infinite/binary streams in memory!)
  function mehediReadBoundedTextFromFetchResp(shihabRespClone, mehediMaxBytes, shihabBailOnBinary, shihabOnText) {
    try {
      if (!shihabRespClone) return;
      if (!shihabRespClone.body || typeof shihabRespClone.body.getReader !== "function") {
        if (typeof shihabRespClone.text === "function") {
          shihabRespClone.text().then((mehediT) => {
            if (mehediT && mehediT.length <= mehediMaxBytes) shihabOnText(mehediT);
          }).catch(() => {});
        }
        return;
      }
      const shihabReader = shihabRespClone.body.getReader();
      const mehediParts = [];
      let shihabTotal = 0;
      const shihabPump = () => {
        shihabReader.read().then((mehediRes) => {
          if (mehediRes && mehediRes.value && mehediRes.value.byteLength > 0) {
            mehediParts.push(mehediRes.value);
            shihabTotal += mehediRes.value.byteLength;
            if (shihabBailOnBinary && mehediParts.length === 1 && mehediRes.value.byteLength >= 7) {
              const b0 = mehediRes.value[0];
              if (b0 !== 0x23 && b0 !== 0x3c && b0 !== 0x7b && b0 !== 0x5b && b0 !== 0x20 && b0 !== 0x0a && b0 !== 0x0d && b0 !== 0x09 && b0 !== 0xef && b0 !== 0x66) {
                try { shihabReader.cancel().catch(() => {}); } catch (_) {}
                return;
              }
            }
            if (!mehediRes.done && shihabTotal < mehediMaxBytes) {
              shihabPump();
              return;
            }
          }
          try { shihabReader.cancel().catch(() => {}); } catch (_) {}
          if (shihabTotal >= 20) {
            const shihabJoined = new Uint8Array(shihabTotal);
            let mehediOff = 0;
            for (const shihabP of mehediParts) {
              shihabJoined.set(shihabP, mehediOff);
              mehediOff += shihabP.byteLength;
            }
            const mehediDecoded = SHIHAB_UTF8_DECODER.decode(shihabJoined);
            const shihabHitByteCap = Boolean(!mehediRes || !mehediRes.done || shihabTotal > mehediMaxBytes || mehediDecoded.length > mehediMaxBytes);
            if (!shihabHitByteCap) {
              shihabOnText(mehediDecoded);
            } else {
              // Salvage completed NDJSON lines strictly within mehediMaxBytes so truncated trailing JSON never discards earlier feed videos!
              const shihabLastNl = mehediDecoded.lastIndexOf("\n", Math.min(mehediMaxBytes, mehediDecoded.length));
              if (shihabLastNl > 20) {
                shihabOnText(mehediDecoded.slice(0, shihabLastNl));
              }
            }
          }
        }).catch(() => {
          try { shihabReader.cancel().catch(() => {}); } catch (_) {}
        });
      };
      shihabPump();
    } catch (_) {}
  }

  const SHIHAB_KNOWN_EMBED_API_URL_RX = /^https?:\/\/[^/]*(?:vimeo\.com|vimeocdn\.com|jwplatform\.com|jwplayer\.com|brightcove\.com|brightcove\.net|wistia\.com|wistia\.net|loom\.com|dailymotion\.com|twitch\.tv|youtube\.com|tiktok\.com|reddit\.com|licdn\.com|linkedin\.com|twimg\.com|x\.com|twitter\.com|facebook\.com|instagram\.com)\//i;

  function shihabIsExplicitManifestRequest(mehediFinalUrl, mehediLowerCt) {
    return (
      mehediLowerCt.includes("mpegurl") ||
      mehediLowerCt.includes("dash+xml") ||
      /\.(m3u8|m3u|mpd)(\?|#|$)/i.test(mehediFinalUrl) ||
      /\/hls[-_]?manifest\b/i.test(mehediFinalUrl)
    );
  }

  function shihabShouldInspectJsonOrXmlBody(mehediFinalUrl, mehediLowerCt) {
    if (mehediLowerCt.includes("text/event-stream")) return false;
    if (mehediLowerCt.includes("dash+xml")) return true;
    if (mehediLowerCt.includes("javascript")) {
      return SHIHAB_IS_META_HOST;
    }
    const shihabLooksJsonOrXml =
      mehediLowerCt.includes("json") ||
      mehediLowerCt.includes("xml") ||
      /\/(graphql|api\/v1\/|youtubei\/v1\/player|ajax\/bz|voyager\/api)/i.test(mehediFinalUrl);
    if (!shihabLooksJsonOrXml) return false;
    if (SHIHAB_IS_KNOWN_VIDEO_PLATFORM_HOST || SHIHAB_KNOWN_EMBED_API_URL_RX.test(mehediFinalUrl)) {
      return true;
    }
    if (SHIHAB_GENERIC_JSON_VIDEO_URL_RX.test(mehediFinalUrl)) {
      return true;
    }
    return false;
  }

  // 2. Hook window.fetch non-destructively (reads up to 128 KB of media clone ONLY when MSE active + LRU capped, plus gated HLS/DASH/JSON manifests)
  try {
    const mehediOrigFetch = window.fetch;
    if (typeof mehediOrigFetch === "function") {
      window.fetch = function (shihabInput) {
        let shihabReqUrl = "";
        try {
          if (typeof shihabInput === "string") shihabReqUrl = shihabInput;
          else if (shihabInput && typeof shihabInput.url === "string") shihabReqUrl = shihabInput.url;
          else if (shihabInput && typeof shihabInput.href === "string") shihabReqUrl = shihabInput.href;
        } catch (_) {}

        const mehediPromise = mehediOrigFetch.apply(this, arguments);
        mehediPromise.then((shihabResp) => {
          try {
            if (!shihabResp || (!shihabResp.ok && shihabResp.status !== 206)) return;
            const mehediFinalUrl = shihabResp.url || shihabReqUrl;
            const shihabCt = (shihabResp.headers && shihabResp.headers.get("content-type")) || "";
            const mehediLowerCt = shihabCt.toLowerCase();
            const shihabClHdr = parseInt((shihabResp.headers && shihabResp.headers.get("content-length")) || "-1", 10);

            const shihabIsExplicitManifest = shihabIsExplicitManifestRequest(mehediFinalUrl, mehediLowerCt);

            if (shihabLooksLikeMediaSliceUrl(mehediFinalUrl, mehediLowerCt)) {
              mehediRememberFetchedSlice(mehediFinalUrl, mehediLowerCt);
              // Fingerprint binary fMP4/MP4 slices ONLY when MediaSource is active and URL hasn't exceeded LRU index cap
              if (
                !shihabIsExplicitManifest &&
                !mehediLowerCt.startsWith("text/") &&
                (shihabHasMediaSource || SHIHAB_IS_META_HOST) &&
                shihabCanIndexMediaUrlForMse(mehediFinalUrl, mehediLowerCt)
              ) {
                try {
                  const mehediMediaClone = shihabResp.clone();
                  if (mehediMediaClone.body && typeof mehediMediaClone.body.getReader === "function") {
                    const shihabReader = mehediMediaClone.body.getReader();
                    const mehediParts = [];
                    let shihabTotalRead = 0;
                    const mehediPump = () => {
                      shihabReader.read().then((mehediChunkRes) => {
                        if (mehediChunkRes && mehediChunkRes.value && mehediChunkRes.value.byteLength > 0) {
                          mehediParts.push(mehediChunkRes.value);
                          shihabTotalRead += mehediChunkRes.value.byteLength;
                          if (!mehediChunkRes.done && shihabTotalRead < 131072) {
                            mehediPump();
                            return;
                          }
                        }
                        if (shihabTotalRead >= 28) {
                          const shihabJoined = new Uint8Array(shihabTotalRead);
                          let mehediOff = 0;
                          for (const shihabP of mehediParts) {
                            shihabJoined.set(shihabP, mehediOff);
                            mehediOff += shihabP.byteLength;
                          }
                          mehediIndexChunkBytesForUrl(mehediFinalUrl, shihabJoined, mehediLowerCt);
                        }
                        try { shihabReader.cancel().catch(() => {}); } catch (_) {}
                      }).catch(() => {
                        try { shihabReader.cancel().catch(() => {}); } catch (_) {}
                      });
                    };
                    mehediPump();
                  }
                } catch (_) {}
              }
            }

            const mehediIsJsonOrXml = shihabShouldInspectJsonOrXmlBody(mehediFinalUrl, mehediLowerCt);

            const shihabIsAmbiguousPlaylist =
              !shihabIsExplicitManifest &&
              !mehediIsJsonOrXml &&
              (shihabClHdr <= 0 || shihabClHdr <= 524288) &&
              (mehediLowerCt === "" || mehediLowerCt.includes("text/plain") || mehediLowerCt.includes("octet-stream") || (mehediLowerCt.startsWith("text/") && !mehediLowerCt.includes("text/vtt"))) &&
              !mehediLowerCt.startsWith("image/") &&
              !mehediLowerCt.startsWith("font/") &&
              !mehediLowerCt.includes("text/css") &&
              !mehediLowerCt.includes("text/html") &&
              !mehediLowerCt.includes("text/vtt") &&
              /(m3u8|m3u|hls|manifest|playlist|master|index|chunklist|stream|video|media)/i.test(mehediFinalUrl);

            if (shihabIsExplicitManifest || mehediIsJsonOrXml) {
              const shihabMaxJsonBytes = SHIHAB_IS_META_HOST ? (8 * 1024 * 1024) : (4 * 1024 * 1024);
              if (shihabClHdr <= 0 || shihabClHdr <= shihabMaxJsonBytes) {
                mehediReadBoundedTextFromFetchResp(shihabResp.clone(), shihabIsExplicitManifest ? 524288 : shihabMaxJsonBytes, false, (mehediBodyText) => {
                  mehediInspectTextBodyIfManifest(mehediBodyText, mehediFinalUrl, mehediLowerCt);
                });
              }
            } else if (shihabIsAmbiguousPlaylist) {
              mehediReadBoundedTextFromFetchResp(shihabResp.clone(), 262144, true, (mehediPeekText) => {
                mehediInspectTextBodyIfManifest(mehediPeekText, mehediFinalUrl, mehediLowerCt);
              });
            }
          } catch (_) {}
        }).catch(() => {});

        return mehediPromise;
      };
    }
  } catch (_) {}

  // 3. Hook XMLHttpRequest non-destructively (handles HLS.js, Video.js, JWPlayer, Shaka, X, LinkedIn!)
  try {
    const shihabOrigXhrOpen = XMLHttpRequest.prototype.open;
    const mehediOrigXhrSend = XMLHttpRequest.prototype.send;
    XMLHttpRequest.prototype.open = function (_shihabMethod, mehediUrl) {
      try {
        this.__shihabReqUrl = typeof mehediUrl === "string" ? mehediUrl : String(mehediUrl || "");
      } catch (_) {}
      return shihabOrigXhrOpen.apply(this, arguments);
    };
    XMLHttpRequest.prototype.send = function () {
      try {
        this.addEventListener("load", function () {
          try {
            if (typeof this.status === "number" && this.status !== 0 && (this.status < 200 || this.status >= 300)) {
              return;
            }
            const mehediFinalUrl = this.responseURL || this.__shihabReqUrl || "";
            const shihabCt = (this.getResponseHeader && this.getResponseHeader("content-type")) || "";
            const mehediLowerCt = shihabCt.toLowerCase();
            if (shihabLooksLikeMediaSliceUrl(mehediFinalUrl, mehediLowerCt)) {
              mehediRememberFetchedSlice(mehediFinalUrl, mehediLowerCt);
              if (
                (shihabHasMediaSource || SHIHAB_IS_META_HOST) &&
                this.responseType === "arraybuffer" &&
                this.response instanceof ArrayBuffer &&
                this.response.byteLength >= 28 &&
                shihabCanIndexMediaUrlForMse(mehediFinalUrl, mehediLowerCt)
              ) {
                mehediIndexChunkBytesForUrl(mehediFinalUrl, new Uint8Array(this.response, 0, Math.min(196608, this.response.byteLength)), mehediLowerCt);
              }
            }
            const shihabIsExplicitManifest = shihabIsExplicitManifestRequest(mehediFinalUrl, mehediLowerCt);
            const shihabAllowJsonOrXml = shihabShouldInspectJsonOrXmlBody(mehediFinalUrl, mehediLowerCt);
            const shihabIsAmbiguousXhrPlaylist =
              !shihabIsExplicitManifest &&
              !shihabAllowJsonOrXml &&
              (mehediLowerCt === "" || mehediLowerCt.includes("text/plain") || mehediLowerCt.includes("octet-stream")) &&
              /(m3u8|m3u|hls|manifest|playlist|master|index|chunklist|stream|video|media)/i.test(mehediFinalUrl);

            if (this.responseType === "" || this.responseType === "text") {
              // Gate URL & Content-Type BEFORE accessing this.responseText to avoid unnecessary UTF-16 decoding!
              if (shihabIsExplicitManifest || shihabAllowJsonOrXml || shihabIsAmbiguousXhrPlaylist) {
                const mehediTxt = this.responseText;
                if (typeof mehediTxt === "string") {
                  mehediInspectTextBodyIfManifest(mehediTxt, mehediFinalUrl, mehediLowerCt);
                }
              }
            } else if (this.responseType === "json") {
              if (shihabAllowJsonOrXml && this.response && typeof this.response === "object") {
                shihabWalkJsonForMediaMetadata(this.response);
              }
            } else if (this.responseType === "arraybuffer" && this.response instanceof ArrayBuffer && this.response.byteLength >= 20 && this.response.byteLength <= 524288) {
              // Some obfuscated HLS.js loaders request playlists with responseType="arraybuffer"
              const shihabHeadBytes = new Uint8Array(this.response, 0, Math.min(16, this.response.byteLength));
              if (shihabHeadBytes[0] === 0x23 && shihabHeadBytes[1] === 0x45 && shihabHeadBytes[2] === 0x58 && shihabHeadBytes[3] === 0x54) {
                const mehediHlsStr = SHIHAB_UTF8_DECODER.decode(new Uint8Array(this.response));
                mehediInspectTextBodyIfManifest(mehediHlsStr, mehediFinalUrl, mehediLowerCt);
              }
            }
          } catch (_) {}
        });
      } catch (_) {}
      return mehediOrigXhrSend.apply(this, arguments);
    };
  } catch (_) {}

  // 4. Scan SSR embedded <script type="application/json"> / ld+json (single JSON.parse, deferred via requestIdleCallback on non-video pages!) + Shadow DOM live <video> elements
  function shihabExtractLdJsonContentUrls(shihabLd) {
    try {
      const mehediRoots = Array.isArray(shihabLd) ? shihabLd : [shihabLd];
      const mehediItems = [];
      for (const shihabR of mehediRoots) {
        if (!shihabR || typeof shihabR !== "object") continue;
        mehediItems.push(shihabR);
        if (Array.isArray(shihabR["@graph"])) {
          for (const mehediG of shihabR["@graph"]) {
            if (mehediG && typeof mehediG === "object") mehediItems.push(mehediG);
          }
        }
      }
      const mehediParseLdDim = (shihabVal) => {
        const mehediRawV = (shihabVal && typeof shihabVal === "object") ? (shihabVal.value || 0) : shihabVal;
        const shihabParsedN = parseInt(String(mehediRawV || "0"), 10);
        return Number.isFinite(shihabParsedN) && shihabParsedN > 0 ? shihabParsedN : 0;
      };
      const shihabLdRef = shihabGetSafeHttpReferer();
      const mehediLdOrg = shihabGetSafeHttpOrigin();
      for (const shihabEntry of mehediItems) {
        const mehediCu = shihabEntry && typeof shihabEntry.contentUrl === "string" ? shihabEntry.contentUrl : "";
        if (mehediCu.startsWith("http") && /\.(mp4|webm|mkv|mov|m4v|m3u8)(\?|#|$)/i.test(mehediCu)) {
          const shihabCleanCu = mehediNormalizeHookMediaUrl(mehediCu);
          if (shihabCleanCu) {
            const mehediIsHlsCu = /\.m3u8(\?|#|$)/i.test(shihabCleanCu);
            const shihabLdGrp = `ld:${shihabFnv1aStringHash(shihabExtractUrlPathKey(shihabCleanCu))}`;
            const shihabLdW = mehediParseLdDim(shihabEntry.width);
            const mehediLdH = mehediParseLdDim(shihabEntry.height);
            const shihabLdSig = `ld:${shihabLdGrp}`;
            if (!mehediEmittedManifestKeys.has(shihabLdSig)) {
              shihabMarkEmittedManifestKey(shihabLdSig);
              shihabPostToContentBridge("mehedi_manifest_streams", {
                shihabStreams: [{
                  shihabUrl: shihabCleanCu,
                  mehediMimeType: mehediIsHlsCu ? "application/vnd.apple.mpegurl" : "video/mp4",
                  shihabExt: mehediIsHlsCu ? "m3u8" : "mp4",
                  mehediTrackRole: "progressive",
                  shihabWidth: shihabLdW,
                  mehediHeight: mehediLdH,
                  shihabResolution: mehediHeightToStandardLabel(shihabLdW, mehediLdH),
                  shihabSizeBytes: -1,
                  shihabGroupKey: shihabLdGrp,
                  mehediAltIds: [shihabLdGrp],
                  mehediCapturedReferer: shihabLdRef,
                  shihabOrigin: mehediLdOrg,
                  shihabSkipBinaryProbe: mehediIsHlsCu,
                  shihabTitleHint: String(shihabEntry.name || "")
                }],
                mehediGroupKey: shihabLdGrp,
                shihabShortcode: "",
                mehediAltIds: [shihabLdGrp],
                mehediTitleHint: String(shihabEntry.name || "")
              });
            }
          }
        }
      }
    } catch (_) {}
  }

  function shihabScanSsrJsonScripts() {
    try {
      const mehediJsonScripts = document.querySelectorAll('script[type="application/json"], script[type="application/ld+json"], script#__UNIVERSAL_DATA_FOR_REHYDRATION__, script#SIGI_STATE, script#__NEXT_DATA__');
      for (const shihabScript of mehediJsonScripts) {
        if (shihabScript.__mehediScanned) continue;
        shihabScript.__mehediScanned = true;
        const mehediRaw = shihabScript.textContent || "";
        if (mehediRaw.length <= 40 || mehediRaw.length >= 8 * 1024 * 1024) continue;
        const shihabHasContentUrl = mehediRaw.includes("contentUrl");
        const shihabHasPlatformJson = shihabTextHasMediaKeywords(mehediRaw, !SHIHAB_IS_KNOWN_VIDEO_PLATFORM_HOST);

        if (!shihabHasContentUrl && !shihabHasPlatformJson) continue;

        if (shihabHasContentUrl) {
          // Single JSON.parse for ld+json / contentUrl scripts (avoid double parse!)
          try {
            const shihabParsedLd = JSON.parse(mehediRaw.trimStart());
            if (shihabHasPlatformJson) {
              shihabWalkJsonForMediaMetadata(shihabParsedLd);
            }
            shihabExtractLdJsonContentUrls(shihabParsedLd);
          } catch (_) {
            if (shihabHasPlatformJson) {
              mehediInspectTextBodyIfManifest(mehediRaw, location.href, "application/json");
            }
          }
        } else {
          mehediInspectTextBodyIfManifest(mehediRaw, location.href, "application/json");
        }
      }
    } catch (_) {}
  }

  let shihabLateSsrTimerId = null;
  function shihabInstallMetaLateSsrObserver() {
    if (!SHIHAB_IS_META_HOST || typeof MutationObserver !== "function") return;
    try {
      const mehediSsrObs = new MutationObserver((shihabMuts) => {
        let shihabFoundNewJsonScript = false;
        for (let i = 0; i < shihabMuts.length && !shihabFoundNewJsonScript; i++) {
          const shihabAdded = shihabMuts[i] && shihabMuts[i].addedNodes;
          if (!shihabAdded) continue;
          for (let j = 0; j < shihabAdded.length; j++) {
            const mehediN = shihabAdded[j];
            if (mehediN && mehediN.nodeType === 1 && mehediN.tagName === "SCRIPT" && mehediN.getAttribute && mehediN.getAttribute("type") === "application/json" && !mehediN.__mehediScanned) {
              shihabFoundNewJsonScript = true;
              break;
            }
          }
        }
        if (shihabFoundNewJsonScript && !shihabLateSsrTimerId) {
          shihabLateSsrTimerId = setTimeout(() => {
            shihabLateSsrTimerId = null;
            shihabScanSsrJsonScripts();
          }, 220);
        }
      });
      // Observe ONLY direct children of head/body (subtree: false) and auto-disconnect after 20s so infinite feed scrolling has ZERO observer cost!
      if (document.head) mehediSsrObs.observe(document.head, { childList: true, subtree: false });
      if (document.body) mehediSsrObs.observe(document.body, { childList: true, subtree: false });
      setTimeout(() => {
        try { mehediSsrObs.disconnect(); } catch (_) {}
      }, 20000);
    } catch (_) {}
  }

  function shihabScanInitialDomPayloads(shihabForceImmediateScripts) {
    try {
      if (window.ytInitialPlayerResponse && typeof window.ytInitialPlayerResponse === "object") {
        mehediInspectYouTubePlayerResponse(window.ytInitialPlayerResponse);
      }
      const shihabVideos = shihabCollectVideosDeepHook(document, []);
      for (const mehediVid of shihabVideos) {
        mehediInspectLiveDomVideoElement(mehediVid);
      }
      if (shihabForceImmediateScripts || shihabVideos.length > 0 || SHIHAB_IS_KNOWN_VIDEO_PLATFORM_HOST) {
        shihabScanSsrJsonScripts();
      } else if (typeof window.requestIdleCallback === "function") {
        window.requestIdleCallback(() => { shihabScanSsrJsonScripts(); }, { timeout: 400 });
      } else {
        setTimeout(shihabScanSsrJsonScripts, 50);
      }
    } catch (_) {}
  }

  // Detect ACTUAL Encrypted Media Extensions (EME / Widevine / PlayReady / FairPlay DRM) playback
  // (Never trigger false DRM on speculative navigator.requestMediaKeySystemAccess capability probes!)
  function shihabNotifyEmeDrmDetected(mehediKeySystem) {
    try {
      window.postMessage(
        {
          __shihabMehediPageHook: true,
          mehediKind: "shihab_eme_drm_detected",
          shihabPayload: { keySystem: String(mehediKeySystem || "EME") }
        },
        shihabGetSafePostOrigin()
      );
    } catch (_) {}
  }

  try {
    if (typeof HTMLMediaElement !== "undefined" && HTMLMediaElement.prototype && typeof HTMLMediaElement.prototype.setMediaKeys === "function") {
      const mehediOrigSetMk = HTMLMediaElement.prototype.setMediaKeys;
      HTMLMediaElement.prototype.setMediaKeys = function (shihabMediaKeys) {
        if (shihabMediaKeys) {
          shihabNotifyEmeDrmDetected("EME MediaKeys");
        }
        return mehediOrigSetMk.apply(this, arguments);
      };
    }
  } catch (_) {}

  document.addEventListener(
    "encrypted",
    (shihabEncEvt) => {
      const mehediTarget = (shihabEncEvt && typeof shihabEncEvt.composedPath === "function" ? shihabEncEvt.composedPath()[0] : shihabEncEvt.target) || (shihabEncEvt && shihabEncEvt.target);
      if (mehediTarget && mehediTarget.tagName === "VIDEO") {
        shihabNotifyEmeDrmDetected(shihabEncEvt.initDataType || "encrypted-video");
      }
    },
    { capture: true, passive: true }
  );

  for (const mehediEvtName of ["play", "loadedmetadata", "pointerover"]) {
    document.addEventListener(
      mehediEvtName,
      (shihabEvt) => {
        const shihabTarget = (shihabEvt && typeof shihabEvt.composedPath === "function" ? shihabEvt.composedPath()[0] : shihabEvt.target) || (shihabEvt && shihabEvt.target);
        if (shihabTarget && shihabTarget.tagName === "VIDEO") {
          if (mehediEvtName === "pointerover") {
            const shihabNow = Date.now();
            const mehediPrevHover = shihabPointerOverCooldownMap.get(shihabTarget) || 0;
            if (shihabNow - mehediPrevHover < 2000) {
              return;
            }
            shihabPointerOverCooldownMap.set(shihabTarget, shihabNow);
          }
          if (shihabTarget.mediaKeys) {
            shihabNotifyEmeDrmDetected("video.mediaKeys");
          }
          mehediInspectLiveDomVideoElement(shihabTarget);
        }
      },
      { capture: true, passive: true }
    );
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", () => {
      shihabScanInitialDomPayloads(false);
      shihabInstallMetaLateSsrObserver();
    }, { once: true });
  } else {
    shihabScanInitialDomPayloads(false);
    shihabInstallMetaLateSsrObserver();
  }
  window.addEventListener("yt-navigate-finish", () => {
    mehediLastKnownHookHref = location.href;
    mehediEmittedManifestKeys.clear();
    mehediRecentManifestPayloads.length = 0;
    shihabRecentBlobBindings.clear();
    setTimeout(() => shihabScanInitialDomPayloads(true), 250);
  });
  window.addEventListener("message", (shihabEv) => {
    try {
      if (shihabEv.source !== window || !shihabEv.data) return;
      shihabResetHookNavigationCachesIfChanged();
      if (shihabEv.data.__shihabInspectVideoUid) {
        const mehediTargetUid = String(shihabEv.data.__shihabInspectVideoUid);
        const shihabMatchingVid = shihabFindVideoByUidDeepHook(mehediTargetUid);
        if (shihabMatchingVid) {
          mehediInspectLiveDomVideoElement(shihabMatchingVid);
        }
        return;
      }
      if (shihabEv.data.__shihabResolveYtInMainWorld) {
        shihabResolveYouTubeInPageMainWorld(
          String(shihabEv.data.__shihabResolveYtInMainWorld || ""),
          String(shihabEv.data.mehediVisitorData || "")
        );
        return;
      }
      if (shihabEv.data.__shihabMehediContentPing === true) {
        const shihabSafeOrigin = shihabGetSafePostOrigin();
        const mehediShouldReplay = shihabEv.data.shihabReplayBuffered !== false;
        // Replay buffered network manifests & exact MSE blob bindings (essential for initial sync AND ↻ re-track on paginated Home Feed!)
        if (mehediShouldReplay) {
          for (const shihabPayload of mehediRecentManifestPayloads) {
            try {
              window.postMessage({ __shihabMehediPageHook: true, mehediKind: "mehedi_manifest_streams", shihabPayload: Object.assign({}, shihabPayload, { shihabIsReplay: true }) }, shihabSafeOrigin);
            } catch (_) {}
          }
          for (const mehediBindPayload of shihabRecentBlobBindings.values()) {
            if (!mehediBindPayload || !mehediBindPayload.mehediExactByteMatch) continue;
            try {
              window.postMessage({ __shihabMehediPageHook: true, mehediKind: "shihab_mse_blob_binding", shihabPayload: mehediBindPayload }, shihabSafeOrigin);
            } catch (_) {}
          }
        }
        if (shihabEv.data.shihabIsInitialSync === true) {
          return;
        }
        mehediEmittedManifestKeys.clear();
        const mehediScripts = document.querySelectorAll('script[type="application/json"], script[type="application/ld+json"], script#__UNIVERSAL_DATA_FOR_REHYDRATION__, script#SIGI_STATE, script#__NEXT_DATA__');
        for (const shihabSc of mehediScripts) {
          shihabSc.__mehediScanned = false;
        }
        shihabScanInitialDomPayloads(true);
      }
    } catch (_) {}
  });
})();
