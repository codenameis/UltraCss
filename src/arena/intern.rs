use crate::error::CssError;
use crate::values::{ComputedValue, ShadowLayer};

use super::cold::{
    ColdInherited, CustomEnvSpan, CustomVarPair, encode_cold_item, hash_cold_inherited,
    hash_custom_pairs, hash_length_pct, hash_shadow_layers, lookup_cold_item,
};
use super::handle::HANDLE_ID_MAX;
use super::hot::{
    HotInherited, HotNonInherited, KIND_LENGTH_PCT, get_scalar_kind, hash_hot_inh,
    hash_hot_non_inh, set_scalar_kind,
};
use super::index::{hash_bytes, hash_u64_pair, hash_u32_slice};
use super::mod_arena::StyleArena;
use super::style_ref::FontFamilyIter;

#[inline]
fn alloc_id_checked(len: usize, arena: &'static str, limit: u32) -> Result<u32, CssError> {
    match u32::try_from(len) {
        Ok(id) if id <= limit => Ok(id),
        _ => Err(CssError::ArenaCapacityExceeded { arena, limit }),
    }
}

impl StyleArena {
    pub fn intern_string(&mut self, s: &str) -> Result<u32, CssError> {
        let bytes = s.as_bytes();
        let h = hash_bytes(bytes);
        if let Some(hit) = self.string_index.find(h, |idx| {
            let Some(&(off, len)) = self.string_spans.get(idx as usize) else {
                return false;
            };
            len as usize == bytes.len()
                && self
                    .strings
                    .get(off as usize..off as usize + len as usize)
                    == Some(bytes)
        }) {
            return Ok(hit);
        }
        let off = alloc_id_checked(self.strings.len(), "strings_bytes", u32::MAX)?;
        let len = u16::try_from(bytes.len()).map_err(|_| CssError::ArenaCapacityExceeded {
            arena: "string_item_len",
            limit: u32::from(u16::MAX),
        })?;
        let id = alloc_id_checked(self.string_spans.len(), "strings", HANDLE_ID_MAX)?;
        self.strings.extend_from_slice(bytes);
        self.string_spans.push((off, len));
        self.string_index.push(h, id);
        Ok(id)
    }

    #[inline]
    pub fn get_string(&self, id: u32) -> &str {
        let Some(&(off, len)) = self.string_spans.get(id as usize) else {
            return "";
        };
        let s = off as usize;
        let e = s.saturating_add(len as usize);
        let slice = self.strings.get(s..e).unwrap_or(&[]);
        core::str::from_utf8(slice).unwrap_or("")
    }

    pub fn intern_font_family_list(&mut self, names: &[&str]) -> Result<u32, CssError> {
        if names.is_empty() {
            return Ok(0);
        }
        let mut ids = [0u32; 32];
        let count = names.len().min(ids.len());
        for (i, &name) in names.iter().take(count).enumerate() {
            ids[i] = self.intern_string(name)?;
        }
        let slice = &ids[..count];
        let h = hash_u32_slice(slice);
        if let Some(hit) = self.font_family_index.find(h, |idx| {
            let Some(&(start, len)) = self.font_family_spans.get(idx as usize) else {
                return false;
            };
            self.font_family_items
                .get(start as usize..start as usize + len as usize)
                == Some(slice)
        }) {
            return Ok(hit);
        }
        let start = alloc_id_checked(self.font_family_items.len(), "font_family_items", u32::MAX)?;
        let len = u16::try_from(slice.len()).map_err(|_| CssError::ArenaCapacityExceeded {
            arena: "font_family_span",
            limit: u32::from(u16::MAX),
        })?;
        let id = alloc_id_checked(
            self.font_family_spans.len(),
            "font_family_lists",
            HANDLE_ID_MAX,
        )?;
        self.font_family_items.extend_from_slice(slice);
        self.font_family_spans.push((start, len));
        self.font_family_index.push(h, id);
        Ok(id)
    }

    #[inline]
    pub(crate) fn font_family_span_ids(&self, id: u32) -> &[u32] {
        let Some(&(start, len)) = self.font_family_spans.get(id as usize) else {
            return &[];
        };
        let s = start as usize;
        let e = s.saturating_add(len as usize);
        self.font_family_items.get(s..e).unwrap_or(&[])
    }

    #[inline]
    pub fn font_family_iter(&self, slice_id: u32) -> FontFamilyIter<'_> {
        FontFamilyIter::new(self, self.font_family_span_ids(slice_id))
    }

    pub fn intern_shadow_list(&mut self, layers: &[ShadowLayer]) -> Result<u32, CssError> {
        let h = hash_shadow_layers(layers);
        if let Some(hit) = self.shadow_index.find(h, |idx| {
            let Some(&(start, len)) = self.shadow_spans.get(idx as usize) else {
                return false;
            };
            self.shadow_layers
                .get(start as usize..start as usize + len as usize)
                == Some(layers)
        }) {
            return Ok(hit);
        }
        let start = alloc_id_checked(self.shadow_layers.len(), "shadow_layers", u32::MAX)?;
        let len = u16::try_from(layers.len()).map_err(|_| CssError::ArenaCapacityExceeded {
            arena: "shadow_span",
            limit: u32::from(u16::MAX),
        })?;
        let id = alloc_id_checked(self.shadow_spans.len(), "shadow_spans", HANDLE_ID_MAX)?;
        self.shadow_layers.extend_from_slice(layers);
        self.shadow_spans.push((start, len));
        self.shadow_index.push(h, id);
        Ok(id)
    }

    #[inline]
    pub fn get_shadow_list(&self, id: u32) -> &[ShadowLayer] {
        let Some(&(start, len)) = self.shadow_spans.get(id as usize) else {
            return &[];
        };
        let s = start as usize;
        let e = s.saturating_add(len as usize);
        self.shadow_layers.get(s..e).unwrap_or(&[])
    }

    pub fn intern_length_pct(&mut self, px: f32, pct: f32) -> Result<u32, CssError> {
        let h = hash_length_pct(px, pct);
        let px_b = px.to_bits();
        let pct_b = pct.to_bits();
        if let Some(hit) = self.length_pct_index.find(h, |idx| {
            self.length_pcts
                .get(idx as usize)
                .is_some_and(|&(epx, epct)| epx.to_bits() == px_b && epct.to_bits() == pct_b)
        }) {
            return Ok(hit);
        }
        let id = alloc_id_checked(self.length_pcts.len(), "length_pcts", HANDLE_ID_MAX)?;
        self.length_pcts.push((px, pct));
        self.length_pct_index.push(h, id);
        Ok(id)
    }

    #[inline]
    pub fn get_length_pct(&self, id: u32) -> Option<(f32, f32)> {
        self.length_pcts.get(id as usize).copied()
    }

    #[inline]
    pub fn get_inh_scalar(&self, rec: &HotInherited, slot: usize) -> Option<ComputedValue> {
        let kind = get_scalar_kind(&rec.scalar_kinds, slot);
        let raw = *rec.scalars.get(slot)?;
        if kind == KIND_LENGTH_PCT {
            let (px, pct) = self.get_length_pct(raw)?;
            Some(ComputedValue::LengthPct { px, pct })
        } else {
            super::hot::decode_scalar(kind, raw)
        }
    }

    #[inline]
    pub fn get_non_inh_scalar(&self, rec: &HotNonInherited, slot: usize) -> Option<ComputedValue> {
        let kind = get_scalar_kind(&rec.scalar_kinds, slot);
        let raw = *rec.scalars.get(slot)?;
        if kind == KIND_LENGTH_PCT {
            let (px, pct) = self.get_length_pct(raw)?;
            Some(ComputedValue::LengthPct { px, pct })
        } else {
            super::hot::decode_scalar(kind, raw)
        }
    }

    #[inline]
    pub fn set_inh_scalar(
        &mut self,
        rec: &mut HotInherited,
        slot: usize,
        val: ComputedValue,
    ) -> Result<(), CssError> {
        if let ComputedValue::LengthPct { px, pct } = val {
            if let Some(dst) = rec.scalars.get_mut(slot) {
                let id = self.intern_length_pct(px, pct)?;
                *dst = id;
                set_scalar_kind(&mut rec.scalar_kinds, slot, KIND_LENGTH_PCT);
            }
        } else {
            rec.set_scalar(slot, val);
        }
        Ok(())
    }

    #[inline]
    pub fn set_non_inh_scalar(
        &mut self,
        rec: &mut HotNonInherited,
        slot: usize,
        val: ComputedValue,
    ) -> Result<(), CssError> {
        if let ComputedValue::LengthPct { px, pct } = val {
            if let Some(dst) = rec.scalars.get_mut(slot) {
                let id = self.intern_length_pct(px, pct)?;
                *dst = id;
                set_scalar_kind(&mut rec.scalar_kinds, slot, KIND_LENGTH_PCT);
            }
        } else {
            rec.set_scalar(slot, val);
        }
        Ok(())
    }

    pub fn intern_cold_inherited(&mut self, rec: ColdInherited) -> Result<u16, CssError> {
        let h = hash_cold_inherited(&rec);
        if let Some(hit) = self
            .cold_inh_index
            .find(h, |idx| self.cold_inherited.get(idx as usize) == Some(&rec))
        {
            return u16::try_from(hit).map_err(|_| CssError::ArenaCapacityExceeded {
                arena: "cold_inherited",
                limit: u32::from(u16::MAX),
            });
        }
        let id = u16::try_from(self.cold_inherited.len()).map_err(|_| {
            CssError::ArenaCapacityExceeded {
                arena: "cold_inherited",
                limit: u32::from(u16::MAX),
            }
        })?;
        self.cold_inherited.push(rec);
        self.cold_inh_index.push(h, u32::from(id));
        Ok(id)
    }

    pub fn intern_inherited(&mut self, rec: HotInherited) -> Result<u32, CssError> {
        let h = hash_hot_inh(&rec);
        if let Some(hit) = self
            .inh_index
            .find(h, |idx| self.hot_inherited.get(idx as usize) == Some(&rec))
        {
            return Ok(hit);
        }
        let id = u32::try_from(self.hot_inherited.len()).unwrap_or(u32::MAX);
        if id > HANDLE_ID_MAX {
            return Err(CssError::ArenaCapacityExceeded {
                arena: "hot_inherited",
                limit: HANDLE_ID_MAX,
            });
        }
        self.hot_inherited.push(rec);
        self.inh_index.push(h, id);
        Ok(id)
    }

    pub fn intern_non_inherited(&mut self, rec: HotNonInherited) -> Result<u32, CssError> {
        let h = hash_hot_non_inh(&rec);
        if let Some(hit) = self
            .non_inh_index
            .find(h, |idx| self.hot_non_inherited.get(idx as usize) == Some(&rec))
        {
            return Ok(hit);
        }
        let id = u32::try_from(self.hot_non_inherited.len()).unwrap_or(u32::MAX);
        if id > HANDLE_ID_MAX {
            return Err(CssError::ArenaCapacityExceeded {
                arena: "hot_non_inherited",
                limit: HANDLE_ID_MAX,
            });
        }
        self.hot_non_inherited.push(rec);
        self.non_inh_index.push(h, id);
        Ok(id)
    }

    pub fn intern_custom_env(&mut self, pairs: &[CustomVarPair]) -> Result<u32, CssError> {
        if pairs.is_empty() {
            return Ok(0);
        }
        let h = hash_custom_pairs(pairs);
        if let Some(hit) = self.custom_env_index.find(h, |idx| {
            let Some(&span) = self.custom_envs.get(idx as usize) else {
                return false;
            };
            span.len as usize == pairs.len()
                && self
                    .custom_vars
                    .get(span.start as usize..span.start as usize + pairs.len())
                    == Some(pairs)
        }) {
            return Ok(hit);
        }
        let start = alloc_id_checked(self.custom_vars.len(), "custom_vars", u32::MAX)?;
        let len = u16::try_from(pairs.len()).map_err(|_| CssError::ArenaCapacityExceeded {
            arena: "custom_env_span",
            limit: u32::from(u16::MAX),
        })?;
        let id = alloc_id_checked(self.custom_envs.len(), "custom_envs", HANDLE_ID_MAX)?;
        self.custom_vars.extend_from_slice(pairs);
        self.custom_envs.push(CustomEnvSpan { start, len });
        self.custom_env_index.push(h, id);
        Ok(id)
    }

    #[inline]
    pub fn custom_env_slice(&self, env_id: u32) -> &[CustomVarPair] {
        let Some(&span) = self.custom_envs.get(env_id as usize) else {
            return &[];
        };
        let s = span.start as usize;
        let e = s.saturating_add(span.len as usize);
        self.custom_vars.get(s..e).unwrap_or(&[])
    }

    pub fn intern_cold_group(
        &mut self,
        group: usize,
        entries: &[(u16, ComputedValue)],
    ) -> Result<u32, CssError> {
        let Some(index) = self.cold_indexes.get_mut(group) else {
            return Err(CssError::ArenaCapacityExceeded {
                arena: "cold_group_index",
                limit: (self.cold_indexes.len().saturating_sub(1)) as u32,
            });
        };
        let Some(records) = self.cold_records.get_mut(group) else {
            return Err(CssError::ArenaCapacityExceeded {
                arena: "cold_records",
                limit: (self.cold_records.len().saturating_sub(1)) as u32,
            });
        };
        let tmp_start_u32 = alloc_id_checked(self.cold_items.len(), "cold_items", u32::MAX)?;
        let tmp_start = tmp_start_u32 as usize;
        for &(local_slot, val) in entries {
            encode_cold_item(&mut self.cold_items, local_slot, val);
        }
        let Ok(tmp_len) = u16::try_from(self.cold_items.len().saturating_sub(tmp_start)) else {
            self.cold_items.truncate(tmp_start);
            return Err(CssError::ArenaCapacityExceeded {
                arena: "cold_item_span",
                limit: u32::from(u16::MAX),
            });
        };
        let Some(new_slice) = self.cold_items.get(tmp_start..) else {
            self.cold_items.truncate(tmp_start);
            return Err(CssError::ArenaCapacityExceeded {
                arena: "cold_items",
                limit: u32::MAX,
            });
        };
        let h = hash_u32_slice(new_slice);
        if let Some(hit) = index.find(h, |idx| {
            let Some(&(rec_start, rec_len)) = records.get(idx as usize) else {
                return false;
            };
            let Some(tail) = self.cold_items.get(tmp_start..) else {
                return false;
            };
            rec_len == tmp_len
                && self
                    .cold_items
                    .get(rec_start as usize..rec_start as usize + rec_len as usize)
                    == Some(tail)
        }) {
            self.cold_items.truncate(tmp_start);
            return Ok(hit);
        }
        let Ok(rec_id) = alloc_id_checked(records.len(), "cold_records", HANDLE_ID_MAX) else {
            self.cold_items.truncate(tmp_start);
            return Err(CssError::ArenaCapacityExceeded {
                arena: "cold_records",
                limit: HANDLE_ID_MAX,
            });
        };
        records.push((tmp_start_u32, tmp_len));
        index.push(h, rec_id);
        Ok(rec_id)
    }

    pub fn push_cold_mask_pool(
        &mut self,
        group_ids: &[Option<u32>; 16],
    ) -> Result<(u16, u32), CssError> {
        let mut mask = 0u16;
        let mut temp = [0u32; 16];
        let mut count = 0usize;
        for (g, id_opt) in group_ids.iter().enumerate() {
            if let Some(rid) = *id_opt {
                mask |= 1u16 << g;
                temp[count] = rid;
                count += 1;
            }
        }
        if mask == 0 {
            return Ok((0, 0));
        }
        let slice = &temp[..count];
        let h = hash_u64_pair(u64::from(mask), hash_u32_slice(slice));
        if let Some(eid) = self.cold_pool_index.find(h, |idx| {
            let Some(&(em, eoff, elen)) = self.cold_pool_entries.get(idx as usize) else {
                return false;
            };
            em == mask
                && usize::from(elen) == count
                && self.cold_pool.get(eoff as usize..eoff as usize + count) == Some(slice)
        }) && let Some(&(em, eoff, _)) = self.cold_pool_entries.get(eid as usize)
        {
            return Ok((em, eoff));
        }
        let off = alloc_id_checked(self.cold_pool.len(), "cold_pool", u32::MAX)?;
        let eid = alloc_id_checked(
            self.cold_pool_entries.len(),
            "cold_pool_entries",
            HANDLE_ID_MAX,
        )?;
        self.cold_pool.extend_from_slice(slice);
        self.cold_pool_entries.push((mask, off, count as u8));
        self.cold_pool_index.push(h, eid);
        Ok((mask, off))
    }

    #[inline]
    pub fn read_cold_value(
        &self,
        cold_mask: u16,
        cold_offset: u32,
        group: usize,
        local_slot: u16,
    ) -> Option<ComputedValue> {
        let bit = 1u16.checked_shl(group as u32)?;
        if (cold_mask & bit) == 0 {
            return None;
        }
        let pop = (cold_mask & (bit - 1)).count_ones();
        let rec_id = *self.cold_pool.get((cold_offset + pop) as usize)?;
        let &(start, len) = self.cold_records.get(group)?.get(rec_id as usize)?;
        let words = self
            .cold_items
            .get(start as usize..start as usize + len as usize)?;
        lookup_cold_item(words, local_slot)
    }
}
