package main

import (
	"context"
	"encoding/json"
	"time"
)

type iceServer struct {
	URLs       []string `json:"urls"`
	Username   string   `json:"username"`
	Credential string   `json:"credential"`
}
type candidate struct {
	Type string `json:"type"`
	Addr string `json:"addr"`
}
type peers struct {
	Candidates []candidate `json:"candidates"`
	Servers    []iceServer `json:"ice_config"`
	Master     bool        `json:"is_master"`
}
type offer struct {
	Key    string `json:"wg_pub_key"`
	Peers  peers  `json:"peer_desc"`
	Secret string `json:"stun_session_secret"`
}
type serverInfo struct {
	Key      string `json:"wg_pub_key"`
	Peers    peers  `json:"peer_desc"`
	Echo     string `json:"udp_echo_addr"`
	EchoPort uint16 `json:"udp_echo_port"`
	Tunnel   string `json:"tunnel_addr"`
}
type negotiation struct {
	IP     string     `json:"client_ip"`
	Server serverInfo `json:"server_info"`
}

func (a *account) rpc(ctx context.Context, g grant, access accessGrant, payload map[string]any, target any) error {
	ctx, cancel := context.WithTimeout(ctx, 35*time.Second)
	defer cancel()
	payload["secret"] = access.Secret
	code, data, err := send(ctx, a.api, cloudURL+"/teleport", map[string]any{"token": access.Token, "payload": payload}, &g)
	if err != nil {
		return err
	}
	var response struct{ TeleportRequestID string }
	if code != 200 || json.Unmarshal(data, &response) != nil || !identifier(response.TeleportRequestID) {
		return errSignaling
	}
	for ctx.Err() == nil {
		code, data, err = send(ctx, a.api, cloudURL+"/teleport/"+response.TeleportRequestID, nil, &g)
		if err != nil {
			return err
		}
		switch code {
		case 200:
			var kind struct {
				Type string `json:"response_type"`
			}
			if json.Unmarshal(data, &kind) != nil {
				return errProtocol
			}
			if kind.Type != "" {
				if json.Unmarshal(data, target) != nil {
					return errProtocol
				}
				return nil
			}
		case 202, 204, 404:
		default:
			return errSignaling
		}
		if !pause(ctx, 550*time.Millisecond) {
			break
		}
	}
	return errSignaling
}

func (a *account) ice(ctx context.Context, g grant, access accessGrant) ([]iceServer, error) {
	var result struct {
		Servers []iceServer `json:"ice_configuration"`
	}
	if err := a.rpc(ctx, g, access, map[string]any{"request_type": "GET_ICE_CONFIGURATION"}, &result); err != nil {
		return nil, err
	}
	if result.Servers == nil || len(result.Servers) > 40 {
		return nil, errProtocol
	}
	return result.Servers, nil
}

func (a *account) negotiate(ctx context.Context, g grant, access accessGrant, who identity, local offer) (negotiation, error) {
	var result negotiation
	err := a.rpc(ctx, g, access, map[string]any{"request_type": "CONNECT", "client_name": who.Name, "client_info": local}, &result)
	if err != nil {
		return negotiation{}, err
	}
	if result.IP == "" || result.Server.Key == "" || len(result.Server.Peers.Candidates) == 0 {
		return negotiation{}, errAccess
	}
	// The adapter only needs the public key, negotiated addresses and endpoints.
	result.Server.Peers.Servers = nil
	return result, nil
}
