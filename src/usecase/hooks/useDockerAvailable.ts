import React from 'react';

import { getDockerAvailable, subscribeDockerAvailable } from '~/usecase/store/dockerAvailability';

export const useDockerAvailable = () => React.useSyncExternalStore(subscribeDockerAvailable, getDockerAvailable);
