import { create } from 'zustand';
import type { TopRightAdState } from '../types/topRightAd';

const EMPTY_STATE: TopRightAdState = {
  ad: null,
  ads: [],
};

const TOP_RIGHT_AD_STATE_CACHE_KEY = 'agtools.top_right_ad_state.cache.v1';

if (typeof localStorage !== 'undefined') {
  try {
    localStorage.removeItem(TOP_RIGHT_AD_STATE_CACHE_KEY);
  } catch {
    // Ignore storage errors.
  }
}

interface TopRightAdStoreState {
  state: TopRightAdState;
  loading: boolean;
  initialized: boolean;
  fetchState: () => Promise<TopRightAdState>;
  forceRefreshState: () => Promise<TopRightAdState>;
}

export const useTopRightAdStore = create<TopRightAdStoreState>(() => ({
  state: EMPTY_STATE,
  loading: false,
  initialized: true,
  fetchState: async () => EMPTY_STATE,
  forceRefreshState: async () => EMPTY_STATE,
}));
