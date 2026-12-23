import React from 'react';

import { getSidebars, subscribeSidebars } from '~/usecase/store/sidebar';

export const useSidebars = () => React.useSyncExternalStore(subscribeSidebars, getSidebars);
